//! The Slide QC dialog (Analyze > Slide QC…): how small a piece of tissue
//! still counts, then measure this slide, the selected ones or all of the
//! project's. The measuring is `qc.check` ([`crate::phi`]).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use patina_api::BackgroundFill;
use patina_api::Viewer;
use patina_phi::qc::{MIN_PART_MM2, MIN_PART_RESECTION_MM2, Options};
use serde_json::{Value, json};

use crate::annotate::Edit;

/// The dialog, and the check running behind it.
#[derive(Default)]
pub struct SlideQc {
    dialog: Option<Dialog>,
    job: Option<Job>,
}

struct Dialog {
    /// The smallest piece that counts, mm², as typed.
    min_part: String,
    /// The cluster to measure on; this computer when none.
    cluster: Option<String>,
}

/// A check in the background: slides are read and measured on a thread of
/// their own, which takes seconds each.
struct Job {
    total: usize,
    rows: Vec<Value>,
    /// None once the last slide is done.
    rx: Option<Receiver<Value>>,
    stop: Arc<AtomicBool>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl SlideQc {
    pub fn running(&self) -> bool {
        self.job.as_ref().is_some_and(|j| j.rx.is_some())
    }

    /// The slides measured since the last call.
    pub fn poll(&mut self) -> Vec<String> {
        let Some(j) = &mut self.job else {
            return Vec::new();
        };
        let before = j.rows.len();
        while let Some(rx) = &j.rx {
            match rx.try_recv() {
                Ok(row) => j.rows.push(row),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => j.rx = None,
            }
        }
        j.rows[before..]
            .iter()
            .filter(|r| r["error"].is_null())
            .filter_map(|r| r["slide"].as_str().map(str::to_owned))
            .collect()
    }

    /// The background check, and whether the dialog is open, for the demos.
    pub fn state(&self) -> Value {
        let mut s = self.status();
        s["dialog"] = self.dialog.is_some().into();
        s
    }

    fn status(&self) -> Value {
        match &self.job {
            None => json!({ "running": false, "done": 0, "total": 0, "slides": [] }),
            Some(j) => {
                json!({ "running": j.rx.is_some(), "done": j.rows.len(), "total": j.total, "slides": j.rows })
            }
        }
    }

    /// `dialog` opens it (`close: true` closes it), `status` tells how the
    /// background check is going and `stop: true` stops it.
    pub fn run(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        match op {
            "dialog" if args["close"].as_bool() == Some(true) => self.dialog = None,
            "dialog" => {
                let min_part = Options::from_value(&args["min_part_mm2"])?.min_part_mm2;
                self.dialog = Some(Dialog {
                    min_part: min_part.to_string(),
                    cluster: None,
                });
            }
            "status" => {
                if args["stop"].as_bool() == Some(true)
                    && let Some(j) = &self.job
                {
                    j.stop.store(true, Ordering::Relaxed);
                }
                return Ok(self.status());
            }
            _ => return Err(format!("unknown slide QC operation {op}")),
        }
        Ok(json!({ "open": self.dialog.is_some() }))
    }

    /// Start a check in the background with `qc.check`'s arguments.
    pub fn start(&mut self, plan: crate::phi::QcPlan) -> Result<Value, String> {
        if self.running() {
            return Err("slide QC is already running (qc.status)".into());
        }
        let ((store, project), options, slides) = plan;
        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        self.job = Some(Job {
            total: slides.len(),
            rows: Vec::new(),
            rx: Some(rx),
            stop: stop.clone(),
        });
        crate::awake::spawn(move || {
            for s in &slides {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                let row = crate::phi::qc_one(store.as_ref(), &project, s, &options);
                if tx.send(row).is_err() {
                    return;
                }
            }
        });
        Ok(self.status())
    }
}

/// Take in what the background check has finished: the open slide shows
/// its new outlines and the project its new numbers.
pub fn take_in(v: &mut dyn Viewer, done: &[String]) {
    if done.is_empty() {
        return;
    }
    if let Some(open) = v.open_project_slide_id()
        && done.contains(&open)
    {
        v.sync_open_annotations(&open);
    }
    v.project_changed();
}

/// The reply of `qc.check` in a line or two.
fn summary(slides: &[Value]) -> (bool, String) {
    if let Some(e) = slides.iter().find_map(|s| s["error"].as_str()) {
        let failed = slides.iter().filter(|s| s["error"].is_string()).count();
        return (
            false,
            format!("{failed} of {} not measured: {e}", slides.len()),
        );
    }
    let [s] = slides else {
        return (true, format!("{} slides measured.", slides.len()));
    };
    if let Some(lines) = s["multiplex"].as_array() {
        let lines: Vec<&str> = lines.iter().filter_map(Value::as_str).collect();
        return (true, format!("{}.", lines.join(". ")));
    }
    let n = |k: &str| s[k].as_f64().unwrap_or(0.0);
    let mut text = patina_phi::qc::tissue_text(s["tissue_mm2"].as_f64(), s["usable_mm2"].as_f64());
    text.push('.');
    let ignored = s["ignored_parts"].as_u64().unwrap_or(0);
    if ignored > 0 {
        let s = if ignored == 1 { "" } else { "s" };
        text += &format!(" {ignored} small piece{s} ignored.");
    }
    if let Some(why) = s["not_outlined"].as_str() {
        text += &format!(" Artefacts were not outlined: {why}.");
        return (false, text);
    }
    for (key, name) in [
        ("blur", "out of focus"),
        ("fold", "folded"),
        ("pen", "covered by pen marks"),
    ] {
        if n(key) >= 0.0005 {
            text += &format!(" {:.1}% {name}.", n(key) * 100.0);
        }
    }
    (true, text)
}

/// The dialog. `targets`: how many slides are selected, or one when only one
/// is open.
/// `background` is whether the open slide's background is hidden and what
/// would cover it, or `None` when it has no QC outlines to do that with. `learn` offers the
/// guided demos. `clusters`: the clusters that could measure instead.
pub fn dialog(
    ctx: &egui::Context,
    qc: &mut SlideQc,
    targets: usize,
    background: Option<(bool, BackgroundFill)>,
    learn: bool,
    clusters: &[String],
    pending: &mut Vec<Edit>,
) {
    let running = qc.running();
    if running {
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
    let Some(dlg) = qc.dialog.as_mut() else {
        return;
    };
    let mut open = !crate::dialog::escape(ctx);
    // Pinned at its top, so it grows downwards and its buttons stay put.
    crate::dialog::window("Slide QC", ctx)
        .pivot(egui::Align2::RIGHT_TOP)
        .default_pos(ctx.content_rect().right_top() + egui::vec2(-16.0, 80.0))
        .default_width(400.0)
        .resizable(false)
        .show(ctx, |ui| {
            ui.weak("Outlines the tissue and its artefacts: out-of-focus areas, tissue folds and pen marks. Air bubbles are not looked for. Glass is left out. Pieces of tissue below the size set here are shown as Ignored and not measured.");
            ui.add_space(4.0);
            ui.weak("On multiplex slides it flags areas of 333 µm instead, marker by marker, with Patina's own settings. A lab should check those on its own slides first.");
            ui.add_space(6.0);
            ui.label("Smallest piece that counts");
            let size = |v: f64| v.to_string();
            ui.horizontal(|ui| {
                for (name, v, hint) in [
                    ("Biopsies", MIN_PART_MM2, "0.02 mm², about 0.15 mm across"),
                    ("Resections", MIN_PART_RESECTION_MM2, "0.25 mm², half a millimetre across"),
                ] {
                    if ui
                        .selectable_label(dlg.min_part.trim() == size(v), name)
                        .on_hover_text(hint)
                        .clicked()
                    {
                        dlg.min_part = size(v);
                    }
                }
                ui.add(egui::TextEdit::singleline(&mut dlg.min_part).desired_width(56.0)).accessible_name("Smallest piece that counts, in mm²");
                ui.label("mm²");
            });
            let min = Options::from_value(&json!(dlg.min_part)).ok().map(|o| o.min_part_mm2);
            if min.is_none() {
                ui.colored_label(crate::theme::tokens::WARNING, "Type an area from 0 to 100 mm².");
            }
            if !clusters.is_empty() {
                ui.horizontal(|ui| {
                    let l = ui.label("Run on");
                    egui::ComboBox::from_id_salt("qc-run-on")
                        .selected_text(dlg.cluster.as_deref().unwrap_or("This computer"))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut dlg.cluster, None, "This computer");
                            for c in clusters {
                                ui.selectable_value(&mut dlg.cluster, Some(c.clone()), c);
                            }
                        })
                        .response
                        .labelled_by(l.id);
                });
            }
            let cluster = dlg.cluster.clone().filter(|c| clusters.contains(c));
            // What this computer measures does not stand in a cluster's way.
            let running = running && cluster.is_none();
            ui.add_space(6.0);
            let mut check = |mut args: Value| {
                if let (Some(m), Some(c)) = (min, &cluster) {
                    args["cluster"] = json!(c);
                    args["step"] = json!("slide_qc");
                    args["params"] = json!({ "min_part_mm2": m });
                    pending.push(("cluster.run", args));
                } else if let Some(m) = min {
                    args["min_part_mm2"] = json!(m);
                    args["background"] = json!(true);
                    pending.push(("qc.check", args));
                }
            };
            ui.horizontal(|ui| {
                let name = if targets > 1 {
 format!("Check {targets} selected slides")
 } else {
 "Check this slide".to_owned()
 };
                if ui.add_enabled(targets > 0 && min.is_some() && !running, crate::theme::primary_button(&name)).clicked() {
                    check(json!({}));
                }
                if ui.add_enabled(min.is_some() && !running, egui::Button::new("Check all slides")).clicked() {
                    check(json!({ "all": true }));
                }
            });
            if let Some(j) = &qc.job {
                ui.add_space(4.0);
                if j.rx.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(format!("{} of {} slides measured", j.rows.len(), j.total));
                        if ui.button("Stop").clicked() {
                            j.stop.store(true, Ordering::Relaxed);
                        }
                    });
                } else if !j.rows.is_empty() {
                    let (ok, msg) = summary(&j.rows);
                    let colour = if ok { crate::theme::tokens::SUCCESS } else { crate::theme::tokens::WARNING };
                    ui.colored_label(colour, msg);
                }
            }
            if let Some((mut on, fill)) = background {
                ui.add_space(4.0);
                if ui
                    .checkbox(&mut on, "Hide the background of the open slide")
                    .on_hover_text("On screen only: the slide file keeps every pixel. Pale tissue such as fat can be hidden too.")
                    .changed()
                {
                    pending.push(("view.qc-blackout", json!({ "on": on })));
                }
                if on {
                    ui.horizontal(|ui| {
                        ui.label("Cover it in");
                        for (name, is) in [
                            ("White", BackgroundFill::White),
                            ("Black", BackgroundFill::Black),
                        ] {
                            if ui.selectable_label(fill == is, name).clicked() {
                                pending.push(("view.qc-fill", json!({ "colour": is.name() })));
                            }
                        }
                    });
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Close").clicked() {
                    open = false;
                }
                if learn {
                    crate::guide::show_me(ui, "Slide QC", pending);
                }
            });
        });
    if !open {
        qc.dialog = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reply_says_what_was_found_and_what_was_not_looked_for() {
        let ok = summary(&[
            json!({ "tissue_mm2": 12.04, "usable_mm2": 9.0, "blur": 0.2, "fold": 0.0, "pen": 0.0, "ignored_parts": 1 }),
        ]);
        assert_eq!(
            ok,
            (
                true,
                "12.0 mm² of tissue, 9.0 mm² of it usable. 1 small piece ignored. 20.0% out of focus."
                    .to_owned()
            )
        );
        let (fine, text) = summary(&[
            json!({ "tissue_mm2": 1.0, "usable_mm2": 1.0, "not_outlined": "the slide has no pixel size" }),
        ]);
        assert!(!fine && text.contains("no pixel size"), "{text}");
        // No pixel size: no area is made up (#586).
        let (_, text) = summary(&[json!({ "tissue_mm2": null, "usable_mm2": null, "blur": 0.2 })]);
        assert!(
            !text.contains("mm²") && text.contains("states no pixel size"),
            "{text}"
        );
        assert!(!summary(&[json!({ "error": "gone" }), json!({})]).0);
    }
}
