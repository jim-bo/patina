//! Running a guided demo ([`crate::guide`]): the card over the app that says
//! what to do, the ring round the control to press, noticing that it
//! was done, and doing it for the person (or a test, or a recording) with
//! real pointer input.

use egui::{
    Modifiers, PointerButton, Pos2, Rect as ERect, RichText, Stroke, StrokeKind, Vec2 as EVec2,
};
use patina_core::project::NewSlide;
use serde_json::json;

use super::*;
use crate::guide::{Controls, Guide, How, SLIDES, Step};
use crate::theme::tokens;

const WIDTH: f32 = 760.0;
/// How long a step may take after it was done for the person, by the clock
/// on the wall: work in the background does not wait for frames.
const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(240);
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
    step: usize,
    phase: Phase,
    play: Play,
    /// When the step began, and the state then.
    began: Option<(f64, Value)>,
    /// How many of the step's actions the guide has done, and when the last.
    acted: (usize, f64),
    acted_wall: std::time::Instant,
    checked: f64,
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
        self.note = None;
        if self.play == Play::Step {
            self.play = Play::Person;
        }
    }
}

#[derive(Default)]
pub(super) struct Guides {
    pub(super) run: Option<Run>,
    list: bool,
    folded: bool,
    /// How tall the card was drawn.
    height: f32,
}

impl Guides {
    pub(super) fn running(&self) -> bool {
        self.run.is_some()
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
        s["alignments_open"] = self.alignments.is_open().into();
        s
    }

    pub(super) fn guide_op(&mut self, op: &str) -> Result<Value, String> {
        let (op, id) = op.split_once('/').unwrap_or((op, ""));
        match op {
            "open" => self.guides.list = true,
            "fold" => self.guides.folded = !self.guides.folded,
            "start" | "play" => {
                let g = crate::guide::find(id)?;
                self.start_guide(g)?;
                if op == "play" {
                    self.guides.run.as_mut().expect("just started").play = Play::All;
                }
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

    /// A fresh project with the demo's slides, in a file of its own: the
    /// person's library never sees it.
    fn start_guide(&mut self, g: &'static Guide) -> Result<(), String> {
        if self.compare.busy() {
            return Err("an alignment is still running: start the demo when it is done".into());
        }
        // Ends a demo that is running, and lets go of its file.
        self.close_guide();
        let dir = self.guide_dir();
        let slides = dir.join("slides");
        std::fs::create_dir_all(&slides).map_err(|e| format!("{}: {e}", slides.display()))?;
        for s in &g.slides {
            let (_, bytes) = SLIDES
                .iter()
                .find(|(f, _)| *f == s.file)
                .ok_or(format!("no demo slide {}", s.file))?;
            let path = slides.join(&s.file);
            if std::fs::metadata(&path).is_ok_and(|m| m.len() == bytes.len() as u64) {
                continue;
            }
            std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        let file = dir.join(format!("{}.patina", g.id));
        for end in ["", "-wal", "-shm"] {
            let old = dir.join(format!("{}.patina{end}", g.id));
            if old.exists() {
                std::fs::remove_file(&old).map_err(|e| format!("{}: {e}", old.display()))?;
            }
        }
        let title = format!("Demo: {}", g.title);
        let session =
            crate::project::open_local(&file.to_string_lossy(), Some(&title), &self.actor())?;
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
        self.project = Some(session);
        self.project_changed();
        self.compare.last_run = Value::Null;
        self.compare.lens = None;
        self.compare_op_inner("link", &json!({ "mode": "off" }))?;
        self.open_project_slide(&open.ok_or("the demo opens no slide")?)?;
        self.nav.home = false;
        self.nav.work = false;
        self.catalog.open = false;
        self.set_mode(crate::nav::Mode::Slide)?;
        self.guides.list = false;
        self.guides.folded = false;
        self.guides.run = Some(Run {
            guide: g,
            step: 0,
            phase: Phase::Waiting,
            play: Play::Person,
            began: None,
            acted: (0, 0.0),
            acted_wall: std::time::Instant::now(),
            checked: 0.0,
            note: None,
        });
        Ok(())
    }

    fn close_guide(&mut self) {
        let Some(run) = self.guides.run.take() else {
            return;
        };
        // Only the demo's own project, if the person has not opened another.
        let own = self.guide_dir().join(format!("{}.patina", run.guide.id));
        let open = self.project.as_ref().and_then(|p| p.path.clone());
        if open.is_some_and(|p| std::path::Path::new(&p) == own) {
            self.alignments = Default::default();
            self.close_project();
            self.compare = Default::default();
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
        let frame = egui::Frame::window(&ctx.global_style())
            .fill(tokens::BG_APP)
            .stroke(Stroke::new(1.0, crate::theme::accent()))
            .corner_radius(tokens::RADIUS_LARGE)
            .inner_margin(egui::Margin::symmetric(14, 10));
        let width = (ctx.content_rect().width() - 24.0).min(WIDTH);
        let card = egui::Area::new(egui::Id::unique("guide-card"))
            .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -12.0])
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
        self.state.guides.height = card.response.rect.height();
        if let Some(text) = report {
            self.guide_report(&text);
        }
        if let Some(op) = op
            && let Err(e) = self.state.guide_op(op)
        {
            self.state.notice = Some(e);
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
                format!("Report saved in {}", dir.display())
            }
            Err(e) => e,
        });
    }

    /// The list of demos, when open.
    fn guide_list(&mut self, ctx: &egui::Context) {
        if !self.state.guides.list {
            return;
        }
        let mut open = !crate::dialog::escape(ctx);
        let mut start = None;
        crate::dialog::window("Guided demos", ctx)
            .open(&mut open)
            .resizable(false)
            .show(ctx, |ui| {
                ui.set_width(480.0);
                ui.weak(
                    "Walk through a workflow in the real app, on public slides. Your own \
                     project is saved and closed first, and a demo changes nothing in it.",
                );
                let mut area = "";
                for g in crate::guide::all() {
                    if g.area != area {
                        area = &g.area;
                        ui.add_space(10.0);
                        ui.strong(area);
                    }
                    ui.add_space(4.0);
                    boxed(ui, tokens::BG_APP, tokens::BORDER, |ui| {
                        ui.horizontal(|ui| {
                            ui.strong(&g.title);
                            ui.weak(format!("{} steps, about {} min", g.steps.len(), g.minutes));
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
        self.state.guides.list = open;
        if let Some(op) = start
            && let Err(e) = self.state.guide_op(&op)
        {
            self.state.notice = Some(e);
        }
    }

    /// After the window is drawn: point at the control, notice what was
    /// done, and act when it is the guide's turn.
    pub(super) fn guide_frame(&mut self, ctx: &egui::Context) {
        self.guide_list(ctx);
        self.guide_card(ctx);
        crate::dialog::keep_clear(ctx, self.state.guides.taken());
        if self.state.guides.run.is_none() {
            return;
        }
        ctx.enable_accesskit();
        // The demo's own project was closed, or another opened.
        let run = self.state.guides.run.as_ref().expect("a run");
        let own = self
            .state
            .guide_dir()
            .join(format!("{}.patina", run.guide.id));
        let path = self.state.project.as_ref().and_then(|p| p.path.as_ref());
        if path.is_none_or(|p| std::path::Path::new(p) != own) {
            self.state.guides.run = None;
            self.state.notice = Some("The guided demo ended: its project was closed".into());
            return;
        }
        let now = ctx.input(|i| i.time);
        self.guide_check(now);
        let target = self.guide_target(ctx);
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
        let p = self
            .state
            .pane_viewport(k)?
            .slide_to_screen(on_slide, to_rect(pane));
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
                if play == Play::All && now - at > looking(step) {
                    self.guide_go_on();
                }
            }
            Phase::Waiting if !step.acts() => {
                if now - began > reading(step) && !run.last() {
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
                        Some(on_slide(ctx, on.how, r.center(), to))
                    }
                    _ => None,
                };
                let run = self.state.guides.run.as_mut().expect("a run");
                run.acted_wall = std::time::Instant::now();
                if let Some(frames) = frames {
                    run.acted = (acted + 1, now);
                    self.auto.input.extend(frames);
                } else if let Some(c) = &step.command {
                    run.acted = (all, now);
                    self.invoke_ui(c, &json!({}));
                } else if now - since > pause + 10.0 {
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
        ui.label("What is wrong? Saved on this computer with a picture of the window.");
        ui.add(
            egui::TextEdit::multiline(text)
                .desired_rows(2)
                .desired_width(f32::INFINITY),
        );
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
                let b = ui.button("Do it for me");
                if b.on_hover_text("Watch the guide do this step").clicked() {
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

fn on_slide(ctx: &egui::Context, how: How, a: Pos2, b: Option<Pos2>) -> Frames {
    let mut f = from_here(ctx, a);
    match how {
        How::Point => {
            let b = b.unwrap_or(a);
            f.extend(glide(ctx, a, b, 3.0));
            f.extend(glide(ctx, b, a, 2.0));
        }
        How::Zoom => {
            let n = frames(ctx, 1.2);
            for _ in 0..n {
                f.push(vec![egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: EVec2::new(0.0, 250.0 / n as f32),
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
