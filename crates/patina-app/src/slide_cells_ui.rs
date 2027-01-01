//! Counting the cells of a project's slides into its patient data: the
//! window that asks where, shows how far it is and says what came of it.
//! [`patina_core::slide_cells`] does the counting, on a thread of its own.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use eframe::egui::{self, Ui};
use patina_core::analysis::CANCELLED;
use patina_core::project::{ProjectId, ProjectStore, Slide};
use patina_core::slide_cells::{self, Compared, Left, OnSlide, Report, What, Work};

use patina_core::spatial::groups::{self, Model};

use crate::loader::block_on;
use crate::project::Session;
use crate::theme::tokens;

/// What is on a slide, as the project has it.
pub fn read(store: &dyn ProjectStore, p: &ProjectId, s: &Slide) -> Result<OnSlide, String> {
    let cells = block_on(store.read_detections(p, &s.id)).map_err(|e| e.to_string())?;
    let cells = cells.unwrap_or_default();
    let (mut drawn, mut size) = (Vec::new(), None);
    if !cells.is_empty() {
        let saved = block_on(store.load_annotations(p, &s.id)).map_err(|e| e.to_string())?;
        drawn = patina_core::geojson::parse(&saved.features)?.0;
    }
    // Says how much of an outline is on the slide.
    if !drawn.is_empty() {
        let file = crate::project::open_uri(&s.uri).ok();
        size = file.and_then(|f| slide_cells::size_of(f.info()));
    }
    Ok(OnSlide {
        cells,
        drawn,
        microns_per_pixel: slide_cells::pixel_size(s),
        size,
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
    /// In place of counting: measure distances or make groups, as on the open
    /// slide.
    like: Option<What>,
    /// The groups of the open slide, for when they are chosen again.
    learned: Option<Model>,
    /// The ids of the only slides to look at; all of them where it is empty.
    only: Vec<String>,
    job: Option<Job>,
    outcome: Option<Result<Report, String>>,
}

impl CellCount {
    /// The window that measures every slide as one was.
    pub fn of(what: What) -> Self {
        Self {
            like: Some(what),
            ..Self::default()
        }
    }

    /// The window that brings a table up to date, for these slides.
    pub fn again(what: What, slides: Vec<String>) -> Self {
        let (within, like) = match what {
            What::Counts(within) => (within, None),
            other => (String::new(), Some(other)),
        };
        Self {
            within,
            like,
            only: slides,
            ..Self::default()
        }
    }

    fn start(&mut self, p: &Session, ctx: &egui::Context) {
        let (tx, rx) = channel();
        let (store, id): (Arc<dyn ProjectStore>, _) = (p.store.clone(), p.id.clone());
        let (only, ctx) = (self.only.clone(), ctx.clone());
        let within = || What::Counts(self.within.clone());
        let what = self.like.clone().unwrap_or_else(within);
        self.outcome = None;
        self.job = Some(Job {
            done: 0,
            total: match only.len() {
                0 => p.slides.len(),
                n => n,
            },
            rx,
        });
        crate::awake::spawn(move || {
            // Read now: which cells are counted is kept with the numbers.
            let every = patina_core::project::SlideQuery::default();
            let all = store.query_slides(&id, &every);
            let mut slides = match block_on(all) {
                Ok(all) => all,
                Err(e) => {
                    let _ = tx.send(News::Over(Box::new(Err(e.to_string()))));
                    return ctx.request_repaint();
                }
            };
            if !only.is_empty() {
                slides.retain(|s| only.contains(&s.id));
            }
            let look = |s: &Slide| read(store.as_ref(), &id, s);
            // Nobody listens any more once it was stopped.
            let work = slide_cells::run(&slides, &what, look, |_| {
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

/// Whether to find the groups of the open slide on the others, or to learn
/// new ones on all of them.
fn groups_form(ui: &mut Ui, s: &mut groups::Settings, learned: &mut Option<Model>, ready: bool) {
    // Learned together, no slide's own groups are the yardstick, so this
    // comes first.
    let first = learned.is_none();
    ui.weak("Puts the cells already detected on every slide in groups by the classes of the cells around them, and the share of each group beside its patient's data, a row for each slide. It detects no new cells.");
    ui.add_space(8.0);
    if s.like.is_some() {
        learned.clone_from(&s.like);
    }
    let Some(own) = learned else { return };
    let mut again = s.like.is_some() && !first;
    ui.add_enabled_ui(ready, |ui| {
        ui.radio_value(
            &mut again,
            false,
            "New groups, learned on all slides together",
        )
        .on_hover_text("Each slide counts the same, however many cells it has");
        ui.add_enabled_ui(!again, |ui| {
            ui.horizontal(|ui| {
                ui.add_space(24.0);
                let l = ui.label("Nearest cells");
                ui.add(egui::DragValue::new(&mut s.near).range(3..=100))
                    .labelled_by(l.id);
                let l = ui.label("Groups");
                ui.add(egui::DragValue::new(&mut s.groups).range(2..=groups::COLORS.len()))
                    .labelled_by(l.id);
            });
        });
        ui.radio_value(&mut again, true, format!("The {}", own.title()))
            .on_hover_text(
                "Surroundings that no cell of that slide has go to the nearest of its groups",
            );
    });
    s.like = again.then(|| own.clone());
    if !s.within.is_empty() {
        ui.weak(format!("Only cells in outlines of {}.", s.within));
    }
}

/// The window. Gives the groups that are to be shown on the open slide.
pub fn dialog(ctx: &egui::Context, p: &mut Session) -> Option<Model> {
    let mut d = p.ui.cell_count.take()?;
    let mut show = None;
    let mut open = !crate::dialog::escape(ctx);
    let classes = p.slides.iter().flat_map(|s| s.annotation_counts.keys());
    let classes: BTreeSet<&String> = classes.filter(|c| !c.is_empty()).collect();
    let title = match d.like {
        Some(What::Groups(_)) => "Group cells on every slide",
        Some(_) => "Measure distances on every slide",
        None => "Count cells on slides",
    };
    crate::dialog::window(title, ctx)
        .default_width(460.0)
        .resizable(false)
        .show(ctx, |ui| {
            if let Some(What::Groups(s)) = &mut d.like {
                groups_form(ui, s, &mut d.learned, d.job.is_none());
            } else if let Some(what) = &d.like {
                ui.label(what.table_name().1);
                ui.weak("Measures the cells already detected on every slide of the project in the same way, and puts the numbers beside its patient's data, a row for each slide. It detects no new cells.");
            } else {
            ui.weak("Puts the cells already detected on each slide beside its patient's data: how many there are, the share of each class, and how many per mm². It detects no new cells.");
            ui.add_space(8.0);
            let every = "All detected cells of a slide";
            let of = |c: &str| format!("Only those in outlines of {c}");
            ui.add_enabled_ui(d.job.is_none() && d.only.is_empty(), |ui| {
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
            if !d.only.is_empty() {
                ui.add_space(8.0);
                ui.label(format!("Looks at {} again. Any other slides keep their numbers.", slides(d.only.len())));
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
                    ui.colored_label(tokens::SUCCESS, format!("{} {}.", if d.like.is_some() { "Measured" } else { "Counted the cells of" }, slides(r.slides)));
                    if let Some(c) = &r.compared {
                        side_by_side(ui, c);
                        let b = ui.button("Show these groups on this slide");
                        if b.clicked() {
                            show.clone_from(&r.groups);
                        }
                    }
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
                if ui.add_enabled(ready, crate::theme::primary_button(if d.like.is_some() { "Measure" } else { "Count" })).clicked() {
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
    show
}

/// The share of each group on each slide.
fn side_by_side(ui: &mut Ui, c: &Compared) {
    egui::ScrollArea::horizontal()
        .id_salt("groups-compared")
        .show(ui, |ui| {
            egui::Grid::new("groups-compared").show(ui, |ui| {
                ui.weak("Mostly around the cells");
                for s in &c.slides {
                    ui.strong(&s.name);
                }
                ui.end_row();
                for (g, (name, [r, g2, b])) in c.groups.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let size = egui::Vec2::splat(12.0);
                        let (at, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                        let color = egui::Color32::from_rgb(*r, *g2, *b);
                        ui.painter().circle_filled(at.center(), 5.0, color);
                        ui.label(format!("{}  {name}", g + 1));
                    });
                    for s in &c.slides {
                        ui.label(format!("{:.1}%", s.percent[g]));
                    }
                    ui.end_row();
                }
            });
        });
    if let Some(w) = &c.caution {
        ui.colored_label(tokens::WARNING, w);
    }
}
