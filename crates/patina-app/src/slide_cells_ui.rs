//! Counting the cells of a project's slides into its patient data: the
//! window that asks where, shows how far it is and says what came of it.
//! [`patina_core::slide_cells`] does the counting, on a thread of its own.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use eframe::egui::{self, Ui};
use patina_core::analysis::CANCELLED;
use patina_core::project::{ProjectId, ProjectStore, Slide};
use patina_core::slide_cells::{self, Left, OnSlide, Report, Work};
use patina_core::spatial::Settings;

use crate::loader::block_on;
use crate::project::Session;
use crate::theme::tokens;

/// What is on a slide, as the project has it.
pub fn read(store: &dyn ProjectStore, p: &ProjectId, s: &Slide) -> Result<OnSlide, String> {
    let cells = block_on(store.read_detections(p, &s.id)).map_err(|e| e.to_string())?;
    let cells = cells.unwrap_or_default();
    let mut drawn = Vec::new();
    if !cells.is_empty() {
        let saved = block_on(store.load_annotations(p, &s.id)).map_err(|e| e.to_string())?;
        drawn = patina_core::geojson::parse(&saved.features)?.0;
    }
    Ok(OnSlide {
        cells,
        drawn,
        microns_per_pixel: slide_cells::pixel_size(s),
    })
}

/// The next thing the thread says.
enum News {
    Counted,
    Over(Box<Result<Work, String>>),
}

struct Job {
    done: usize,
    total: usize,
    rx: Receiver<News>,
}

#[derive(Default)]
pub struct CellCount {
    within: String,
    /// In place of counting: measure distances, as on the open slide.
    distances: Option<Settings>,
    job: Option<Job>,
    outcome: Option<Result<Report, String>>,
}

impl CellCount {
    /// The window that measures every slide as one was.
    pub fn of_distances(s: Settings) -> Self {
        Self {
            distances: Some(s),
            ..Self::default()
        }
    }

    fn start(&mut self, p: &Session, ctx: &egui::Context) {
        let (tx, rx) = channel();
        let (store, id): (Arc<dyn ProjectStore>, _) = (p.store.clone(), p.id.clone());
        let (slides, within, ctx) = (p.slides.clone(), self.within.clone(), ctx.clone());
        let distances = self.distances.clone();
        self.outcome = None;
        self.job = Some(Job {
            done: 0,
            total: slides.len(),
            rx,
        });
        std::thread::spawn(move || {
            let look = |s: &Slide| read(store.as_ref(), &id, s);
            // Nobody listens any more once it was stopped.
            let work = slide_cells::run(&slides, &within, distances.as_ref(), look, |_| {
                ctx.request_repaint();
                tx.send(News::Counted).map_err(|_| CANCELLED.to_owned())
            });
            let _ = tx.send(News::Over(Box::new(work)));
            ctx.request_repaint();
        });
    }

    /// What was counted, once: to be stored, and answered with [`Self::end`].
    pub fn finished(&mut self) -> Option<Work> {
        let j = self.job.as_mut()?;
        loop {
            match j.rx.try_recv() {
                Ok(News::Counted) => j.done += 1,
                Err(TryRecvError::Empty) => return None,
                Ok(News::Over(work)) => {
                    self.job = None;
                    match *work {
                        Ok(w) => return Some(w),
                        Err(e) => self.outcome = Some(Err(e)),
                    }
                    return None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.job = None;
                    self.outcome = Some(Err("the counting stopped unexpectedly".into()));
                    return None;
                }
            }
        }
    }

    pub fn end(&mut self, outcome: Result<Report, String>) {
        self.outcome = Some(outcome);
    }
}

fn slides(n: usize) -> String {
    format!("{n} slide{}", if n == 1 { "" } else { "s" })
}

fn left(ui: &mut Ui, list: &[Left], n: usize, what: &str) {
    if n == 0 {
        return;
    }
    egui::CollapsingHeader::new(format!("{} {what}", slides(n)))
        .id_salt(what)
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt((what, "list"))
                .max_height(160.0)
                .show(ui, |ui| {
                    for l in list {
                        ui.label(format!("{}: {}", l.name, l.why));
                    }
                    if n > list.len() {
                        ui.weak(format!("and {} more", n - list.len()));
                    }
                });
        });
}

pub fn dialog(ctx: &egui::Context, p: &mut Session) {
    let Some(mut d) = p.ui.cell_count.take() else {
        return;
    };
    let mut open = !crate::dialog::escape(ctx);
    let classes = p.slides.iter().flat_map(|s| s.annotation_counts.keys());
    let classes: BTreeSet<&String> = classes.filter(|c| !c.is_empty()).collect();
    let title = match d.distances {
        Some(_) => "Measure distances on every slide",
        None => "Count cells on slides",
    };
    crate::dialog::window(title, ctx)
        .default_width(460.0)
        .resizable(false)
        .show(ctx, |ui| {
            if let Some(s) = &d.distances {
                ui.label(slide_cells::distances_name(s).1);
                ui.weak("Measures the cells already detected on every slide of the project in the same way, and puts the numbers beside its patient's data, a row for each slide. It detects no new cells.");
            } else {
            ui.weak("Puts the cells already detected on each slide beside its patient's data: how many there are, the share of each class, and how many per mm². It detects no new cells.");
            ui.add_space(8.0);
            let every = "All detected cells of a slide";
            let of = |c: &str| format!("Only those in outlines of {c}");
            ui.add_enabled_ui(d.job.is_none(), |ui| {
                ui.horizontal(|ui| {
                    let l = ui.label("Which cells");
                    let now = if d.within.is_empty() { every.to_owned() } else { of(&d.within) };
                    egui::ComboBox::from_id_salt("count-cells-in")
                        .selected_text(now)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut d.within, String::new(), every);
                            for c in classes {
                                ui.selectable_value(&mut d.within, c.clone(), of(c));
                            }
                        })
                        .response
                        .labelled_by(l.id);
                });
            });
            ui.weak(if d.within.is_empty() {
                "A slide searched as a whole has bare glass on it, so it gets no number per mm². Choose a class of outline to compare densities."
            } else {
                "Overlapping outlines are counted once. There is no number per mm² where the cells were not searched for in all of the outlines."
            });
            }
            ui.add_space(8.0);
            let mut stop = false;
            if let Some(j) = &d.job {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(format!("{} of {} done", j.done, slides(j.total)));
                    stop = ui.button("Stop").clicked();
                });
            }
            if stop {
                d.job = None;
                d.outcome = Some(Err("Stopped. Nothing was changed.".into()));
            }
            match &d.outcome {
                Some(Ok(r)) => {
                    ui.colored_label(tokens::SUCCESS, format!("{} {}.", if d.distances.is_some() { "Measured" } else { "Counted the cells of" }, slides(r.slides)));
                    ui.label("Choose the numbers to show next to Measured, above the charts. No one has checked these cells.");
                    left(ui, &r.left_out, r.left_out_count, "left out");
                    left(ui, &r.no_density, r.no_density_count, "without a number per mm²");
                }
                Some(Err(e)) => {
                    ui.colored_label(tokens::WARNING, e);
                }
                None => {}
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let ready = d.job.is_none();
                if ui.add_enabled(ready, crate::theme::primary_button(if d.distances.is_some() { "Measure" } else { "Count" })).clicked() {
                    d.start(p, ctx);
                }
                if ui.button("Close").clicked() {
                    open = false;
                }
            });
        });
    if open {
        p.ui.cell_count = Some(d);
    }
}
