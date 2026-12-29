//! Running a guided demo ([`crate::guide`]): the card over the app that says
//! what to do, the ring round the control to press, noticing that it
//! was done, and doing it for the person (or a test, or a recording) with
//! real pointer input.

use egui::{
    Modifiers, PointerButton, Pos2, Rect as ERect, RichText, Stroke, StrokeKind, Vec2 as EVec2,
};
use patina_anatomy::run::Outliner;
use patina_core::analysis::{CANCELLED, Progress};
use patina_core::project::NewSlide;
use serde_json::json;

use super::*;
use crate::guide::{Controls, Guide, How, OnSlide, Step};
use crate::theme::tokens;

const WIDTH: f32 = 760.0;
/// The room most steps need.
const CARD_ROOM: f32 = 212.0;
/// How long a step may take after it was done for the person, by the clock
/// on the wall: work in the background does not wait for frames.
const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(240);
/// How long a control may be missing before the demo gives up on it.
const LOST: std::time::Duration = std::time::Duration::from_secs(10);
/// Seconds a finished step with nothing to look at stays up.
const MOVE_ON: f64 = 0.9;

#[derive(Debug, Clone, PartialEq)]
enum Phase {
    /// Waiting for the person.
    Waiting,
    /// Done, at this time (egui seconds).
    Done(f64),
    /// The app did something else than the demo says it should.
    Wrong(String),
}

/// Who does the steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Play {
    Person,
    /// The guide does this one step.
    Step,
    /// The guide does all of them, at reading speed.
    All,
}

pub(super) struct Run {
    guide: &'static Guide,
    project: String,
    step: usize,
    phase: Phase,
    play: Play,
    /// When the step began, and the state then.
    began: Option<(f64, Value)>,
    /// How many of the step's actions the guide has done, and when the last.
    acted: (usize, f64),
    acted_wall: std::time::Instant,
    checked: f64,
    /// The control to press is not on screen, since then.
    lost: Option<std::time::Instant>,
    tallest: f32,
    /// Where the control to press is, and since when: a window that has just
    /// opened still moves.
    resting: (ERect, f64),
    /// The control last scrolled to: the step, and which of its controls.
    scrolled: Option<(usize, usize)>,
    /// What the person writes under "This looks wrong", while it is open.
    note: Option<String>,
}

impl Run {
    fn at(&self) -> &'static Step {
        &self.guide.steps[self.step]
    }

    fn last(&self) -> bool {
        self.step + 1 == self.guide.steps.len()
    }

    fn go(&mut self, step: usize) {
        self.step = step;
        self.phase = Phase::Waiting;
        self.began = None;
        self.acted = (0, 0.0);
        self.lost = None;
        self.note = None;
        if self.play == Play::Step {
            self.play = Play::Person;
        }
    }
}

/// A demo's slides on their way here: the first time only.
struct Fetch {
    guide: &'static Guide,
    play: bool,
    mb: f64,
    progress: std::sync::Arc<Progress>,
    done: std::sync::mpsc::Receiver<Result<(), String>>,
}

impl Drop for Fetch {
    fn drop(&mut self) {
        self.progress.cancel();
    }
}

#[derive(Default)]
pub(super) struct Guides {
    pub(super) run: Option<Run>,
    fetch: Option<Fetch>,
    /// The person's own library, while a demo runs in one of its own.
    own_library: Option<Option<crate::project::Library>>,
    /// Whether untested workflows were offered, while a demo shows one.
    were_offered: Option<bool>,
    /// What outlines anatomy outside a demo, while one shows outlines that
    /// were made beforehand.
    own_outliner: Option<Arc<dyn Outliner>>,
    /// The layers and cards that were hidden before the demo, and what
    /// covered a hidden background.
    were_hidden: Option<(HashSet<Layer>, crate::blackout::Fills)>,
    list: bool,
    /// The area listed first.
    area: String,
    folded: bool,
    /// How tall the card was drawn.
    height: f32,
}

impl Guides {
    pub(super) fn running(&self) -> bool {
        self.run.is_some()
    }

    pub(super) fn fetching(&self) -> bool {
        self.fetch.is_some()
    }

    /// How much of the bottom to keep the slide clear of: the tallest the
    /// card has been, so that the slide does not move from step to step.
    pub(super) fn reserved(&self) -> f64 {
        match &self.run {
            Some(r) if !self.folded => f64::from(r.tallest),
            _ => 0.0,
        }
    }

    /// How much of the bottom of the window the guide takes.
    pub(super) fn taken(&self) -> f32 {
        match &self.run {
            Some(_) if self.height > 0.0 => self.height + 12.0,
            _ => 0.0,
        }
    }
}

/// Seconds to read `s` at an easy pace.
fn reading(s: &Step) -> f64 {
    let words = [&s.say, &s.act].map(|t| t.split_whitespace().count());
    (words.iter().sum::<usize>() as f64 / 3.5).clamp(1.5, 9.0)
}

fn looking(s: &Step) -> f64 {
    (s.see.split_whitespace().count() as f64 / 3.5).clamp(MOVE_ON, 7.0)
}

impl State {
    fn guide_dir(&self) -> std::path::PathBuf {
        match &self.config_dir {
            Some(d) => d.join("guides"),
            None => std::env::temp_dir().join(format!("patina-guides-{}", std::process::id())),
        }
    }

    /// The state demos look at: the app's own, and what is open.
    fn guide_state(&self) -> Value {
        let mut s = self.state_json();
        s["mode"] = self.current_mode().id().into();
        s["place"] = self.current_place().id().into();
        s["alignments_open"] = self.alignments.is_open().into();
        s["qc"] = self.slide_qc.state();
        s["anatomy"] = self.anatomy.guide_state();
        s["message"] = self.toasts.last().into();
        s["layers"] = json!({
            "blackout": !self.hidden.contains(&Layer::Blackout),
            "blackout_flagged": !self.hidden.contains(&Layer::BlackoutFlagged),
        });
        s["sheet"] = crate::review::open_sheet(self);
        let open = self.open_project_slide_id();
        if let Some(rec) = open.and_then(|id| {
            let p = self.project.as_ref()?;
            p.slides.iter().find(|r| r.id == id)
        }) {
            use patina_core::review::pair;
            s["copy"] = json!({
                "made": pair(rec, patina_core::review_sheet::KEY_COPY_SLIDE),
                "is_one": pair(rec, "review.copy_profile").is_some(),
            });
        }
        let w = &self.workflow_windows;
        s["work"] = json!({
            "open": w.my_work || self.nav.work,
            "progress": w.local_progress.is_some(),
            "running": self.local_run.is_some(),
            "setup": self.guide_run_summary(),
            "choosing": crate::work_ui::setup_choice(&self.ctx),
            "case": self.review_mode.as_ref().map(|_| self.mode_json()),
            "answers": w.tasks.list.first().map(|t| &t.answers),
        });
        s
    }

    /// The first workflow run in the demo's own library, summed up.
    fn guide_run_summary(&self) -> Value {
        let (Some(_), Some(l), Some(p)) = (&self.guides.own_library, &self.library, &self.project)
        else {
            return Value::Null;
        };
        crate::local_workflows::full(&l.store, &p.id)
            .ok()
            .and_then(|(runs, ..)| runs.first().map(|r| r["summary"].clone()))
            .unwrap_or_default()
    }

    pub(super) fn guide_op(&mut self, op: &str) -> Result<Value, String> {
        let (op, id) = op.split_once('/').unwrap_or((op, ""));
        match op {
            "open" => {
                self.guides.list = true;
                self.guides.area = id.to_owned();
            }
            "fold" => self.guides.folded = !self.guides.folded,
            "start" | "play" => {
                let g = crate::guide::find(id)?;
                self.guide_ready_to_start()?;
                self.guides.list = false;
                self.fetch_or_start(g, op == "play")?;
            }
            "state" => {}
            _ => {
                let run = self
                    .guides
                    .run
                    .as_mut()
                    .ok_or("no guided demo is running")?;
                match op {
                    "next" if run.last() => self.close_guide(),
                    "next" => run.go(run.step + 1),
                    "do" if run.phase == Phase::Waiting && run.play == Play::Person => {
                        run.play = Play::Step;
                        run.acted = (0, 0.0);
                    }
                    "do" => {}
                    "close" => self.close_guide(),
                    _ => return Err(format!("no guide operation {op}")),
                }
            }
        }
        self.ctx.request_repaint();
        if let Some(f) = &self.guides.fetch {
            return Ok(json!({ "running": false, "downloading": f.guide.id }));
        }
        let Some(run) = &self.guides.run else {
            return Ok(json!({ "running": false }));
        };
        let (phase, why) = match &run.phase {
            Phase::Waiting => ("waiting", None),
            Phase::Done(_) => ("done", None),
            Phase::Wrong(w) => ("wrong", Some(w)),
        };
        Ok(json!({
            "running": true,
            "guide": run.guide.id,
            "step": run.step + 1,
            "of": run.guide.steps.len(),
            "title": run.at().title,
            "do": run.at().act,
            "should_see": run.at().see,
            "phase": phase,
            "wrong": why,
        }))
    }

    fn guide_ready_to_start(&self) -> Result<(), String> {
        if self.compare.busy()
            || self.slide_qc.running()
            || self.local_run.is_some()
            || self.anatomy.running()
        {
            return Err("work is still going on: start the demo when it is done".into());
        }
        Ok(())
    }

    /// Start `g`, once its slides are here.
    fn fetch_or_start(&mut self, g: &'static Guide, play: bool) -> Result<(), String> {
        use patina_analysis::fetch::{fetch_files, has_file};
        let files = crate::guide::slide_files(g)?;
        let dir = self.guide_dir().join("slides");
        self.guides.fetch = None;
        let missing: u64 = files
            .iter()
            .filter(|f| !has_file(&dir, f))
            .map(|f| f.size)
            .sum();
        if missing == 0 {
            self.start_guide(g)?;
            if play {
                self.guides.run.as_mut().expect("just started").play = Play::All;
            }
            return Ok(());
        }
        let (tx, done) = std::sync::mpsc::channel();
        let progress = std::sync::Arc::new(Progress::new());
        let (p, ctx) = (progress.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let r = fetch_files(&crate::guide::slide_source(), &dir, &files, &p);
            let _ = tx.send(r);
            ctx.request_repaint();
        });
        self.guides.fetch = Some(Fetch {
            guide: g,
            play,
            mb: missing as f64 / 1e6,
            progress,
            done,
        });
        Ok(())
    }

    /// Start the demo whose slides have arrived.
    fn poll_guide_fetch(&mut self) {
        let Some(r) = self
            .guides
            .fetch
            .as_ref()
            .and_then(|f| f.done.try_recv().ok())
        else {
            return;
        };
        let f = self.guides.fetch.take().expect("a download");
        let r = r
            .map_err(|e| {
                format!(
                    "Could not download what this demo opens. It needs the internet the first time. {e}"
                )
            })
            .and_then(|()| self.guide_ready_to_start())
            .and_then(|()| self.fetch_or_start(f.guide, f.play));
        if let Err(e) = r {
            self.notice = Some(Notice::error(e));
        }
    }

    /// A fresh project with the demo's slides, in a file or a library of its
    /// own: the person's library never sees it.
    fn start_guide(&mut self, g: &'static Guide) -> Result<(), String> {
        // Ends a demo that is running, and lets go of its file.
        self.close_guide();
        let dir = self.guide_dir();
        let slides = dir.join("slides");
        let own = dir.join(&g.id);
        if own.exists() {
            std::fs::remove_dir_all(&own).map_err(|e| format!("{}: {e}", own.display()))?;
        }
        std::fs::create_dir_all(&own).map_err(|e| format!("{}: {e}", own.display()))?;
        let title = format!("Demo: {}", g.title);
        let library = match g.library {
            true => Some(crate::project::Library::open(&own, &self.actor())?.0),
            false => None,
        };
        let mut session = match &library {
            Some(l) => l.session(&l.create(&title)?)?,
            None => {
                let file = own.join("demo.patina");
                crate::project::open_local(&file.to_string_lossy(), Some(&title), &self.actor())?
            }
        };
        session.check_phi = g.phi_check;
        let mut open = None;
        for s in &g.slides {
            let new = NewSlide {
                name: s.name.clone(),
                uri: slides.join(&s.file).to_string_lossy().into_owned(),
                ..Default::default()
            };
            let id =
                block_on(session.store.add_slide(&session.id, new)).map_err(|e| e.to_string())?;
            if s.name == g.open {
                open = Some(id);
            }
        }
        self.compare_op_inner("layout", &json!({ "rows": 1, "cols": 1 }))?;
        self.close_project();
        if library.is_some() {
            let own = std::mem::replace(&mut self.library, library);
            self.guides.own_library = Some(own);
            use patina_core::workflow as wft;
            if g.workflow
                .as_ref()
                .is_some_and(|w| !wft::offered_id(w, false))
            {
                self.guides.were_offered = Some(wft::experimental());
                wft::set_experimental(true);
            }
        }
        let id = session.id.clone();
        self.project = Some(session);
        self.project_changed();
        self.slide_qc = Default::default();
        self.guides.were_hidden = Some((self.hidden.clone(), std::mem::take(&mut self.fills)));
        self.hidden
            .extend([Layer::Blackout, Layer::BlackoutFlagged]);
        self.compare.last_run = Value::Null;
        self.compare.lens = None;
        self.compare_op_inner("link", &json!({ "mode": "off" }))?;
        match &g.scan {
            Some(scan) => self.open_guide_scan(&slides.join(&scan.file), scan.leave_out, &own)?,
            None => self.open_project_slide(&open.ok_or("the demo opens no slide")?)?,
        }
        self.nav.home = false;
        self.nav.work = false;
        self.catalog.open = false;
        if g.scan.is_none() {
            self.set_mode(crate::nav::Mode::Slide)?;
        }
        self.hidden.insert(Layer::AnnotationPanel);
        self.guides.list = false;
        self.guides.folded = false;
        self.guides.run = Some(Run {
            guide: g,
            project: id,
            step: 0,
            phase: Phase::Waiting,
            play: Play::Person,
            began: None,
            acted: (0, 0.0),
            acted_wall: std::time::Instant::now(),
            checked: 0.0,
            lost: None,
            tallest: CARD_ROOM,
            resting: (ERect::NOTHING, 0.0),
            scrolled: None,
            note: None,
        });
        Ok(())
    }

    /// Unpack a demo's scan into `own` and open it. Outlining its anatomy
    /// then gives what the network drew on it beforehand.
    fn open_guide_scan(
        &mut self,
        zip: &std::path::Path,
        leave_out: Option<usize>,
        own: &std::path::Path,
    ) -> Result<(), String> {
        unpack(zip, leave_out, own).map_err(|e| format!("{}: {e}", zip.display()))?;
        self.series_keep = false;
        self.open_series(&own.join("scan").to_string_lossy())?;
        self.forget_open_anatomy();
        let view = self.series.as_ref().ok_or("the demo's scan did not open")?;
        let prepared = Prepared {
            series: view.series().series_instance_uid.clone(),
            file: own.join("outlines.dcm"),
            own: self.anatomy.outliner.clone(),
        };
        let own = std::mem::replace(&mut self.anatomy.outliner, Arc::new(prepared));
        self.guides.own_outliner = Some(own);
        Ok(())
    }

    fn close_guide(&mut self) {
        let Some(run) = self.guides.run.take() else {
            return;
        };
        // Only the demo's own project, if the person has not opened another.
        if self.project.as_ref().is_some_and(|p| p.id == run.project) {
            if run.guide.scan.is_some() {
                self.anatomy.cancel();
                self.forget_open_anatomy();
                self.series = None;
            }
            self.alignments = Default::default();
            self.close_project();
            self.compare = Default::default();
        }
        self.put_back_after_guide();
    }

    /// Give the person their own library and layers back.
    fn put_back_after_guide(&mut self) {
        if let Some(own) = self.guides.own_outliner.take() {
            self.anatomy.outliner = own;
        }
        if let Some((hidden, fills)) = self.guides.were_hidden.take() {
            self.hidden = hidden;
            self.fills = fills;
        }
        let Some(own) = self.guides.own_library.take() else {
            return;
        };
        self.library = own;
        self.refresh_library();
        self.workflow_windows = Default::default();
        self.slide_qc = Default::default();
        self.review_mode = None;
        if let Some(were) = self.guides.were_offered.take() {
            patina_core::workflow::set_experimental(were);
        }
    }
}

impl ViewerApp {
    /// The guide's card, over the bottom of the window: what is going on on
    /// the left, what to do on the right. It folds to one line, so nothing
    /// under it is out of reach.
    fn guide_card(&mut self, ctx: &egui::Context) {
        let folded = self.state.guides.folded;
        let Some(run) = &mut self.state.guides.run else {
            return;
        };
        let mut op = None;
        let mut report = None;
        let frame = card_frame(ctx);
        // Clear of the panel on the right, where there is room: its buttons
        // are at the bottom.
        let window = ctx.content_rect().width();
        let side = self.state.side_width;
        let side = if window - side > WIDTH + 24.0 {
            side
        } else {
            0.0
        };
        let width = (window - 24.0).min(WIDTH);
        let card = egui::Area::new(egui::Id::unique("guide-card"))
            .anchor(egui::Align2::CENTER_BOTTOM, [-side / 2.0, -12.0])
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                frame.show(ui, |ui| {
                    if folded {
                        op = folded_card(ui, run);
                        return;
                    }
                    ui.set_width(width - 30.0);
                    card_head(ui, run, &mut op);
                    ui.add_space(8.0);
                    if run.at().act.is_empty() {
                        story(ui, run);
                    } else {
                        ui.columns(2, |c| {
                            // Columns stretch their text to both edges.
                            let left = egui::Layout::top_down(egui::Align::Min);
                            c[0].with_layout(left, |ui| story(ui, run));
                            c[1].with_layout(left, |ui| task(ui, run));
                        });
                    }
                    ui.add_space(8.0);
                    card_foot(ui, run, &mut op, &mut report);
                });
            });
        let guides = &mut self.state.guides;
        guides.height = card.response.rect.height();
        if let Some(run) = guides.run.as_mut().filter(|_| !folded) {
            run.tallest = run.tallest.max(guides.height + 12.0);
        }
        if let Some(text) = report {
            self.guide_report(&text);
        }
        if let Some(op) = op
            && let Err(e) = self.state.guide_op(op)
        {
            self.state.notice = Some(Notice::error(e));
        }
    }

    /// Keep the step, the state and a picture of the window for whoever
    /// fixes it.
    fn guide_report(&mut self, text: &str) {
        let Some(run) = &mut self.state.guides.run else {
            return;
        };
        run.note = None;
        let step = run.at();
        let report = json!({
            "guide": run.guide.id,
            "step": run.step + 1,
            "title": step.title,
            "do": step.act,
            "should_see": step.see,
            "phase": format!("{:?}", run.phase),
            "person_says": text,
            "version": env!("CARGO_PKG_VERSION"),
            "time": crate::actions::now_rfc3339(),
        });
        let time = report["time"]
            .as_str()
            .unwrap_or_default()
            .replace(':', "-");
        let name = format!("{time}-{}-step-{}", run.guide.id, run.step + 1);
        let dir = self.state.guide_dir().join("reports").join(name);
        let mut report = report;
        report["state"] = self.state.guide_state();
        let saved = std::fs::create_dir_all(&dir)
            .and_then(|()| {
                let text = serde_json::to_string_pretty(&report).unwrap_or_default();
                std::fs::write(dir.join("report.json"), text)
            })
            .map_err(|e| format!("Could not save the report in {}: {e}", dir.display()));
        self.state.notice = Some(match saved {
            Ok(()) => {
                self.automate(Cmd::Screenshot(dir.join("window.png")));
                Notice::news(format!("Report saved in {}", dir.display()))
            }
            Err(e) => Notice::error(e),
        });
    }

    /// While a demo's slides are downloading: how far it is, and a way out.
    fn guide_fetch_card(&mut self, ctx: &egui::Context) {
        let Some(f) = &self.state.guides.fetch else {
            return;
        };
        let mut cancel = false;
        egui::Area::new(egui::Id::unique("guide-fetch"))
            .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -12.0])
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                card_frame(ctx).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(format!(
                            "Downloading the {} for “{}” ({:.0} MB, only this once)",
                            if f.guide.scan.is_some() {
                                "scan"
                            } else {
                                "slides"
                            },
                            f.guide.title,
                            f.mb
                        ));
                        cancel = ui.button("Cancel").clicked();
                    });
                });
            });
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
        if cancel {
            self.state.guides.fetch = None;
        }
    }

    /// The list of demos, when open.
    fn guide_list(&mut self, ctx: &egui::Context) {
        if !self.state.guides.list {
            return;
        }
        let mut open = !crate::dialog::escape(ctx);
        let mut start = None;
        let first = self.state.guides.area.clone();
        crate::dialog::window("Guided demos", ctx)
            .open(&mut open)
            .resizable(false)
            .show(ctx, |ui| {
                ui.set_width(480.0);
                ui.weak(
                    "Walk through a workflow in the real app, on public images. Your own \
                     project is saved and closed first, and a demo changes nothing in it.",
                );
                let mut demos: Vec<&Guide> = crate::guide::all().iter().collect();
                demos.sort_by_key(|g| g.area != first);
                let mut area = "";
                let room = (ctx.content_rect().height() - 220.0).max(200.0);
                let list = egui::ScrollArea::vertical().max_height(room);
                list.show(ui, |ui| {
                    for g in demos {
                        if g.area != area {
                            area = &g.area;
                            ui.add_space(10.0);
                            ui.strong(area);
                        }
                        ui.add_space(4.0);
                        boxed(ui, tokens::BG_APP, tokens::BORDER, |ui| {
                            ui.horizontal(|ui| {
                                ui.strong(&g.title);
                                ui.weak(format!(
                                    "{} steps, about {} min",
                                    g.steps.len(),
                                    g.minutes
                                ));
                            });
                            ui.label(&g.about);
                            ui.horizontal(|ui| {
                                let b = ui.add(crate::theme::primary_button("Start"));
                                let name = format!("Start {}", g.title);
                                b.widget_info(|| {
                                    egui::WidgetInfo::labeled(
                                        egui::accesskit::Role::Button,
                                        true,
                                        &name,
                                    )
                                });
                                if b.clicked() {
                                    start = Some(format!("start/{}", g.id));
                                }
                                let watch = ui.button("Watch it");
                                if watch.on_hover_text("The guide does every step").clicked() {
                                    start = Some(format!("play/{}", g.id));
                                }
                            });
                        });
                    }
                });
            });
        self.state.guides.list = open;
        if let Some(op) = start
            && let Err(e) = self.state.guide_op(&op)
        {
            self.state.notice = Some(Notice::error(e));
        }
    }

    /// After the window is drawn: point at the control, notice what was
    /// done, and act when it is the guide's turn.
    pub(super) fn guide_frame(&mut self, ctx: &egui::Context) {
        self.state.poll_guide_fetch();
        self.guide_fetch_card(ctx);
        self.guide_list(ctx);
        self.guide_card(ctx);
        crate::dialog::keep_clear(ctx, self.state.guides.taken());
        if self.state.guides.run.is_none() {
            return;
        }
        ctx.enable_accesskit();
        // The demo's own project was closed, or another opened.
        let run = self.state.guides.run.as_ref().expect("a run");
        if (self.state.project.as_ref()).is_none_or(|p| p.id != run.project) {
            self.state.put_back_after_guide();
            self.state.guides.run = None;
            self.state.notice = Some(Notice::news(
                "The guided demo ended: its project was closed",
            ));
            return;
        }
        let now = ctx.input(|i| i.time);
        self.guide_check(now);
        let target = self.guide_target(ctx);
        self.guide_scroll(ctx, target);
        let run = self.state.guides.run.as_ref().expect("a run");
        if run.phase == Phase::Waiting
            && let Some((_, rect)) = target
            // Once the pointer is on the slide, the ring is in the way.
            && !(run.at().on_slide.is_some()
                && ctx.input(|i| i.pointer.latest_pos().is_some_and(|p| {
                    self.state.compare.rects.iter().any(|r| r.contains(p))
                })))
        {
            ring(ctx, rect, now);
        }
        if run.play != Play::Person {
            pointer(ctx);
        }
        self.guide_play(ctx, now, target);
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
    }

    fn guide_check(&mut self, now: f64) {
        let run = self.state.guides.run.as_ref().expect("a run");
        if run.phase != Phase::Waiting || (run.began.is_some() && now - run.checked < 0.1) {
            return;
        }
        let state = self.state.guide_state();
        let run = self.state.guides.run.as_mut().expect("a run");
        run.checked = now;
        let step = run.at();
        let (_, before) = run.began.get_or_insert_with(|| (now, state.clone()));
        if step.done.is_empty() || crate::guide::unmet(&step.done, &state, before).is_some() {
            return;
        }
        run.phase = match crate::guide::unmet(&step.expect, &state, before) {
            None => Phase::Done(now),
            Some((what, is)) => Phase::Wrong(format!("{} ({what} is {is})", step.expect_say)),
        };
    }

    /// Scrolls to the control the step points at, once: it may be further
    /// down a list or a check than the window shows.
    fn guide_scroll(&mut self, ctx: &egui::Context, target: Option<(usize, ERect)>) {
        let run = self.state.guides.run.as_mut().expect("a run");
        let (Some((i, _)), Phase::Waiting) = (target, &run.phase) else {
            return;
        };
        let Some(name) = run.at().click.get(i) else {
            return;
        };
        if run.scrolled.replace((run.step, i)) == Some((run.step, i)) {
            return;
        }
        let controls = ctx.plugin::<Controls>();
        let node = controls.lock().find(name).map(|c| c.node);
        if let Some(target_node) = node {
            use egui::accesskit::{Action, ActionRequest, TreeId};
            let to = egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::ScrollIntoView,
                target_tree: TreeId::ROOT,
                target_node,
                data: None,
            });
            self.auto.input.extend([vec![to]]);
        }
    }

    /// What the step points at now: which of its actions, and where.
    fn guide_target(&self, ctx: &egui::Context) -> Option<(usize, ERect)> {
        let run = self.state.guides.run.as_ref()?;
        let step = run.at();
        if let Some(on) = &step.on_slide {
            let p = self.slide_point(on.pane, on.at)?;
            return Some((0, ERect::from_center_size(p, EVec2::splat(56.0))));
        }
        let controls = ctx.plugin::<Controls>();
        let controls = controls.lock();
        if let Some(d) = &step.drag {
            return Some((0, controls.find(&d.from)?.rect));
        }
        let mut last = None;
        for (i, name) in step.click.iter().enumerate() {
            if let Some(c) = controls.find(name).filter(|c| c.enabled) {
                last = Some((i, c.rect));
            }
        }
        last
    }

    /// Where a place on pane `k`'s slide (fractions of its size) is in the
    /// window, if it is on screen.
    fn slide_point(&self, k: usize, [x, y]: [f32; 2]) -> Option<Pos2> {
        let pane = *self.state.compare.rects.get(k)?;
        let full = self.state.pane_info(k)?.levels.first()?;
        let on_slide = Vec2::new(
            full.width as f64 * f64::from(x),
            full.height as f64 * f64::from(y),
        );
        let p = self.state.pane_point(k, on_slide)?;
        let p = Pos2::new(p.x as f32, p.y as f32);
        pane.contains(p).then_some(p)
    }

    /// The guide's turn: read, act once things have loaded, look, go on.
    fn guide_play(&mut self, ctx: &egui::Context, now: f64, target: Option<(usize, ERect)>) {
        let run = self.state.guides.run.as_ref().expect("a run");
        let (step, play, began) = (run.at(), run.play, run.began.as_ref().map(|b| b.0));
        let (acted, acted_at) = run.acted;
        // Nothing to look at: the next step follows by itself.
        if let Phase::Done(at) = run.phase
            && step.see.is_empty()
            && step.acts()
            && !run.last()
            && now - at > MOVE_ON
            && !self.auto.active()
        {
            let next = run.step + 1;
            self.state.guides.run.as_mut().expect("a run").go(next);
            return;
        }
        let Some(began) = began.filter(|_| play != Play::Person) else {
            return;
        };
        if self.auto.active() {
            return;
        }
        let quick = play == Play::Step;
        let wrong = |s: &mut State, why: String| {
            s.guides.run.as_mut().expect("a run").phase = Phase::Wrong(why);
        };
        match &run.phase {
            Phase::Wrong(_) => {}
            Phase::Done(at) => {
                let look = match step.acts() {
                    true => looking(step),
                    false => reading(step),
                };
                if play == Play::All && now - at > look {
                    self.guide_go_on();
                }
            }
            Phase::Waiting if !step.acts() => {
                if step.done.is_empty() && now - began > reading(step) && !run.last() {
                    self.guide_go_on();
                }
            }
            Phase::Waiting => {
                let all = step.click.len().max(1);
                if acted >= all {
                    if step.done.is_empty() {
                        if now - acted_at > looking(step) {
                            self.guide_go_on();
                        }
                    } else if run.acted_wall.elapsed() > TIMEOUT {
                        wrong(
                            &mut self.state,
                            format!("Nothing happened after: {}", step.act),
                        );
                    }
                    return;
                }
                let pause = if acted > 0 { 0.7 } else { reading(step) };
                let since = if acted > 0 { acted_at } else { began };
                if (!quick && now - since < pause) || !self.is_settled() {
                    return;
                }
                if let Some((_, r)) = target {
                    let run = self.state.guides.run.as_mut().expect("a run");
                    if (run.resting.0.min - r.min).length() > 0.5 {
                        run.resting = (r, now);
                    }
                    if now - run.resting.1 < 0.3 {
                        return;
                    }
                }
                let frames = match target {
                    Some((i, r)) if !step.click.is_empty() && i == acted => {
                        Some(press(ctx, r.center()))
                    }
                    Some((_, r)) if step.drag.is_some() => {
                        let pane = step.drag.as_ref().map_or(0, |d| d.pane);
                        // Near the top, clear of the guide's own card.
                        let to = self.state.compare.rects.get(pane);
                        to.map(|to| drag(ctx, r.center(), to.lerp_inside(egui::vec2(0.5, 0.4))))
                    }
                    Some((_, r)) if step.on_slide.is_some() => {
                        let on = step.on_slide.as_ref().expect("on the slide");
                        let to = on.to.and_then(|p| self.slide_point(on.pane, p));
                        Some(on_slide(ctx, on, r.center(), to))
                    }
                    _ => None,
                };
                let run = self.state.guides.run.as_mut().expect("a run");
                run.acted_wall = std::time::Instant::now();
                let lost = *run.lost.get_or_insert(run.acted_wall);
                if let Some(frames) = frames {
                    run.acted = (acted + 1, now);
                    run.lost = None;
                    self.auto.input.extend(frames);
                } else if let Some(c) = &step.command {
                    run.acted = (all, now);
                    self.invoke_ui(c, &json!({}));
                } else if lost.elapsed() > LOST {
                    let name = step.click.get(acted).map_or("the slide", String::as_str);
                    wrong(
                        &mut self.state,
                        format!("The guide could not find “{name}” on screen"),
                    );
                }
            }
        }
    }

    fn guide_go_on(&mut self) {
        let run = self.state.guides.run.as_mut().expect("a run");
        if run.play == Play::Step || run.last() {
            run.play = Play::Person;
            return;
        }
        run.go(run.step + 1);
    }

    /// A demo that plays by itself has ended: `Some(Ok)` when every step
    /// did what it should.
    pub fn guide_finished(&self) -> Option<Result<(), String>> {
        if self.state.guides.fetching() {
            return None;
        }
        let Some(run) = &self.state.guides.run else {
            return Some(Err("no guided demo is running".into()));
        };
        match &run.phase {
            Phase::Wrong(why) => Some(Err(format!(
                "{}, step {} ({}): {why}",
                run.guide.id,
                run.step + 1,
                run.at().title
            ))),
            _ if run.last() => Some(Ok(())),
            _ => None,
        }
    }

    /// The step a running demo is at, from 0.
    pub fn guide_step(&self) -> Option<usize> {
        self.state.guides.run.as_ref().map(|r| r.step)
    }
}

/// The files of a zipped scan, without slice `leave_out` (from 1).
fn unpack(
    zip: &std::path::Path,
    leave_out: Option<usize>,
    into: &std::path::Path,
) -> Result<(), String> {
    let file = std::fs::File::open(zip).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    let mut slices = 0;
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).map_err(|e| e.to_string())?;
        let name = f.enclosed_name().ok_or("a file has no usable name")?;
        if name.starts_with("scan") {
            slices += 1;
            if Some(slices) == leave_out {
                continue;
            }
        }
        let to = into.join(name);
        if let Some(folder) = to.parent() {
            std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
        }
        let mut out = std::fs::File::create(&to).map_err(|e| e.to_string())?;
        std::io::copy(&mut f, &mut out).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Gives the outlines made beforehand on a demo's scan, after a moment to
/// see the progress. Any other scan is outlined as always.
struct Prepared {
    series: String,
    file: std::path::PathBuf,
    own: Arc<dyn Outliner>,
}

impl Outliner for Prepared {
    fn to_download(&self, _: bool) -> Option<u64> {
        None
    }

    fn outline(
        &self,
        series: &patina_radiology::Series,
        source: &(dyn patina_radiology::SeriesSource + Sync),
        fast: bool,
        progress: &Progress,
    ) -> Result<Vec<u8>, String> {
        if series.series_instance_uid != self.series {
            return self.own.outline(series, source, fast, progress);
        }
        const BLOCKS: usize = 8;
        progress.set_message("Showing the outlines made beforehand");
        progress.set_total(BLOCKS);
        for _ in 0..BLOCKS {
            std::thread::sleep(std::time::Duration::from_millis(300));
            if progress.cancelled() {
                return Err(CANCELLED.to_owned());
            }
            progress.step();
        }
        std::fs::read(&self.file).map_err(|e| format!("{}: {e}", self.file.display()))
    }
}

fn card_frame(ctx: &egui::Context) -> egui::Frame {
    egui::Frame::window(&ctx.global_style())
        .fill(tokens::BG_APP)
        .stroke(Stroke::new(1.0, crate::theme::accent()))
        .corner_radius(tokens::RADIUS_LARGE)
        .inner_margin(egui::Margin::symmetric(14, 10))
}

fn fold_hint(ui: &egui::Ui, what: &str) -> String {
    let key = ui.ctx().format_shortcut(&crate::guide::FOLD_KEY);
    format!("{what} ({key})")
}

/// One line: the step, and a click to unfold.
fn folded_card(ui: &mut egui::Ui, run: &Run) -> Option<&'static str> {
    let (n, of) = (run.step + 1, run.guide.steps.len());
    let mut op = None;
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("Step {n} of {of}")).color(crate::theme::accent()));
        ui.label(&run.at().title);
        if ui
            .button("Show the guide")
            .on_hover_text(fold_hint(ui, "Unfold it"))
            .clicked()
        {
            op = Some("fold");
        }
    });
    op
}

fn card_head(ui: &mut egui::Ui, run: &Run, op: &mut Option<&'static str>) {
    let (n, of) = (run.step + 1, run.guide.steps.len());
    ui.horizontal(|ui| {
        ui.label(RichText::new(&run.guide.title).color(crate::theme::accent()));
        ui.weak(format!("Step {n} of {of}"));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let close = crate::icons::button(
                ui,
                crate::icons::CLOSE,
                "Close the guided demo",
                "End the demo and close its project",
            );
            if close.clicked() {
                *op = Some("close");
            }
            if ui
                .small_button("Fold away")
                .on_hover_text(fold_hint(ui, "See what is behind it"))
                .clicked()
            {
                *op = Some("fold");
            }
        });
    });
    let size = EVec2::new(ui.available_width(), 3.0);
    let (bar, _) = ui.allocate_exact_size(size, Sense::hover());
    let mut full = bar;
    full.set_width(bar.width() * n as f32 / of as f32);
    ui.painter().rect_filled(bar, 2.0, tokens::CONTROL);
    ui.painter().rect_filled(full, 2.0, crate::theme::accent());
}

/// What is going on. The slides' credit is on the first and last steps.
fn story(ui: &mut egui::Ui, run: &Run) {
    let step = run.at();
    ui.label(RichText::new(&step.title).size(15.5).strong());
    crate::terms_ui::markdown(ui, &step.say);
    if run.step == 0 || run.last() {
        ui.label(
            RichText::new(&run.guide.credit)
                .size(tokens::SMALL_SIZE)
                .weak(),
        );
    }
}

/// What to do, and what should come of it.
fn task(ui: &mut egui::Ui, run: &Run) {
    let step = run.at();
    let line = match run.phase {
        Phase::Waiting => tokens::WARNING,
        _ => tokens::BORDER,
    };
    boxed(ui, tokens::BG_RAISED, line, |ui| {
        crate::terms_ui::markdown(ui, &step.act);
    });
    let done = matches!(run.phase, Phase::Done(_));
    if done && !step.done.is_empty() {
        ui.horizontal(|ui| {
            let tick = crate::icons::icon(crate::icons::CHECK_CIRCLE);
            ui.label(tick.color(tokens::SUCCESS));
            ui.colored_label(tokens::SUCCESS, "Done");
        });
    }
    if !step.see.is_empty() && (done || step.done.is_empty()) {
        ui.weak("What you should see");
        crate::terms_ui::markdown(ui, &step.see);
    }
    if let Phase::Wrong(why) = &run.phase {
        boxed(ui, tokens::BG_RAISED, tokens::ERROR, |ui| {
            ui.colored_label(tokens::ERROR, "This is not what should happen");
            ui.label(why);
        });
    }
}

fn card_foot(
    ui: &mut egui::Ui,
    run: &mut Run,
    op: &mut Option<&'static str>,
    report: &mut Option<String>,
) {
    if let Some(text) = &mut run.note {
        let l = ui.label("What is wrong? Saved on this computer with a picture of the window.");
        ui.add(
            egui::TextEdit::multiline(text)
                .desired_rows(2)
                .desired_width(f32::INFINITY),
        )
        .labelled_by(l.id);
        let mut cancel = false;
        ui.horizontal(|ui| {
            if ui.button("Save report").clicked() {
                *report = Some(std::mem::take(text));
            }
            cancel = ui.button("Cancel").clicked();
        });
        if cancel {
            run.note = None;
        }
        return;
    }
    ui.horizontal(|ui| {
        if ui.small_button("This looks wrong").clicked() {
            run.note = Some(String::new());
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let ready = run.phase != Phase::Waiting || run.at().done.is_empty();
            let words = if run.last() { "Finish" } else { "Next" };
            if ready && ui.add(crate::theme::primary_button(words)).clicked() {
                *op = Some("next");
            }
            if !ready && run.play == Play::Person {
                if !run.at().acts() {
                    ui.spinner();
                } else if ui
                    .button("Do it for me")
                    .on_hover_text("Watch the guide do this step")
                    .clicked()
                {
                    *op = Some("do");
                }
                if ui.button("Skip").clicked() {
                    *op = Some("next");
                }
            }
        });
    });
}

fn boxed(ui: &mut egui::Ui, fill: Color32, line: Color32, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, line))
        .corner_radius(tokens::RADIUS_LARGE)
        .inner_margin(10)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

fn over_everything(ctx: &egui::Context, name: &str) -> egui::Painter {
    ctx.layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::unique(name),
    ))
}

/// A ring that breathes round what to press.
fn ring(ctx: &egui::Context, rect: ERect, now: f64) {
    let p = over_everything(ctx, "guide-ring");
    let beat = ((now * 3.0).sin() * 0.5 + 0.5) as f32;
    let colour = tokens::WARNING;
    let near = rect.expand(4.0);
    p.rect_stroke(near, 8.0, Stroke::new(2.5, colour), StrokeKind::Outside);
    p.rect_stroke(
        near.expand(3.0 + 6.0 * beat),
        10.0,
        Stroke::new(2.0, colour.gamma_multiply(0.7 * (1.0 - beat))),
        StrokeKind::Outside,
    );
}

/// The pointer, while the guide moves it.
fn pointer(ctx: &egui::Context) {
    let Some((at, down)) = ctx.input(|i| i.pointer.latest_pos().map(|p| (p, i.pointer.any_down())))
    else {
        return;
    };
    let p = over_everything(ctx, "guide-pointer");
    if down {
        p.circle_stroke(at, 16.0, Stroke::new(3.0, tokens::WARNING));
    }
    let v = |x: f32, y: f32| at + EVec2::new(x, y);
    // An arrow in two convex parts, so it fills cleanly.
    let line = Stroke::new(1.5, Color32::BLACK);
    for part in [
        vec![v(8.0, 13.0), v(12.5, 22.0), v(9.0, 23.5), v(5.0, 14.5)],
        vec![v(0.0, 0.0), v(14.0, 13.0), v(0.0, 19.0)],
    ] {
        p.add(egui::Shape::convex_polygon(part, Color32::WHITE, line));
    }
}

type Frames = Vec<Vec<egui::Event>>;

fn button(at: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

/// Glide the pointer from `a` to `b`, slowing at both ends.
fn glide(ctx: &egui::Context, a: Pos2, b: Pos2, seconds: f32) -> Frames {
    let frames = frames(ctx, seconds);
    (1..=frames)
        .map(|i| {
            let t = i as f32 / frames as f32;
            let t = t * t * (3.0 - 2.0 * t);
            vec![egui::Event::PointerMoved(a.lerp(b, t))]
        })
        .collect()
}

/// Input goes in one batch a frame, so a move that should take `seconds`
/// takes more of them on a faster screen.
fn frames(ctx: &egui::Context, seconds: f32) -> usize {
    let dt = ctx.input(|i| i.predicted_dt).clamp(1.0 / 120.0, 0.25);
    (seconds / dt).round().max(1.0) as usize
}

fn from_here(ctx: &egui::Context, to: Pos2) -> Frames {
    let here = ctx
        .input(|i| i.pointer.latest_pos())
        .unwrap_or_else(|| ctx.content_rect().center());
    glide(ctx, here, to, 0.9)
}

fn press(ctx: &egui::Context, at: Pos2) -> Frames {
    let mut f = from_here(ctx, at);
    f.push(vec![button(at, true)]);
    f.extend(vec![vec![]; frames(ctx, 0.15)]);
    f.extend([vec![button(at, false)], vec![], vec![]]);
    f
}

fn drag(ctx: &egui::Context, a: Pos2, b: Pos2) -> Frames {
    let mut f = from_here(ctx, a);
    f.push(vec![button(a, true)]);
    f.extend(glide(ctx, a, b, 1.2));
    f.extend([vec![], vec![button(b, false)], vec![], vec![]]);
    f
}

fn on_slide(ctx: &egui::Context, on: &OnSlide, a: Pos2, b: Option<Pos2>) -> Frames {
    let mut f = from_here(ctx, a);
    match on.how {
        How::Point => {
            let b = b.unwrap_or(a);
            f.extend(glide(ctx, a, b, 3.0));
            f.extend(glide(ctx, b, a, 2.0));
        }
        How::Zoom => {
            let n = frames(ctx, 1.2);
            let by = on.by.unwrap_or(250.0);
            for _ in 0..n {
                f.push(vec![egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: EVec2::new(0.0, by / n as f32),
                    phase: egui::TouchPhase::Move,
                    modifiers: Modifiers::NONE,
                    source: egui::MouseWheelSource::Wheel,
                }]);
            }
        }
    }
    f.extend([vec![], vec![]]);
    f
}
