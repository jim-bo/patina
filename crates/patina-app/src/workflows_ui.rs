//! The Workflows section of the menu bar: My work (every case handed to
//! you, on this computer and on each signed-in server) and Templates (the
//! workflows Patina knows, their steps, who does each and where the step
//! order comes from). A run's step-by-step progress is in the progress
//! window ([`crate::work_ui::progress_window`]). See
//! [`patina_core::workflow`] and `docs/workflows.md`.

use egui::{Color32, RichText, Ui};
use patina_api::json;
use patina_core::work::MyWork;
use patina_core::workflow::{self, StepKind, TaskState, Template};

use crate::annotate::Edit;
use crate::theme::tokens;

/// Which Workflows windows are open.
#[derive(Default)]
pub struct Windows {
    pub my_work: bool,
    pub templates: Option<TemplatesView>,
    /// The open slide's tasks in workflows other than PHI review.
    pub tasks: Tasks,
    /// The progress window of a library project's workflow runs.
    pub local_progress: Option<crate::work_ui::Progress>,
}

/// The Templates window: the built-in templates and the one shown.
pub struct TemplatesView {
    pub list: Vec<Template>,
    pub selected: usize,
}

impl TemplatesView {
    /// Every built-in template, showing `select` (an id) when given.
    pub fn new(select: Option<&str>) -> Result<Self, String> {
        let list = workflow::offered();
        let selected = match select {
            None => 0,
            Some(id) => {
                let id = id.split('@').next().unwrap_or(id);
                list.iter()
                    .position(|t| t.id == id)
                    .ok_or_else(|| format!("no template {id}"))?
            }
        };
        Ok(Self { list, selected })
    }
}

/// Colour of a task state, as the progress grid and step strip show it.
pub fn state_colour(s: TaskState) -> Color32 {
    match s {
        TaskState::Done => tokens::SUCCESS,
        TaskState::Ready | TaskState::Running => tokens::ACCENT,
        TaskState::Unsure | TaskState::SentBack | TaskState::Stale => tokens::WARNING,
        TaskState::Failed => tokens::ERROR,
        TaskState::Checking => tokens::TEXT_SECONDARY,
        TaskState::Waiting | TaskState::Skipped => tokens::TEXT_WEAK,
        TaskState::NotHere => tokens::TEXT_SECONDARY,
    }
}

fn kind_label(k: StepKind) -> &'static str {
    match k {
        StepKind::Auto => "automatic",
        StepKind::Human => "person",
        StepKind::Gate => "gate",
        StepKind::Review => "second check",
    }
}

/// The cases in My work: this computer's, then each server's.
fn my_work_body(
    ui: &mut Ui,
    local: Option<&MyWork>,
    servers: &[(String, String, Option<&MyWork>)],
    pending: &mut Vec<Edit>,
) {
    let empty = local.is_none_or(|w| w.is_empty())
        && servers
            .iter()
            .all(|(_, _, w)| w.is_none_or(|w| w.is_empty()));
    if empty {
        ui.weak(
            "Nothing to do. Cases show here when a project's slides have been \
         through the PHI check, or when someone hands you cases in a workflow \
         on a server.",
        );
    }
    if let Some(w) = local.filter(|w| !w.is_empty()) {
        ui.label(RichText::new("This computer").color(tokens::TEXT_WEAK));
        crate::work_ui::my_work(ui, w, None, pending);
        ui.add_space(12.0);
    }
    for (url, name, w) in servers {
        if let Some(w) = w.filter(|w| !w.is_empty()) {
            ui.label(RichText::new(name).color(tokens::TEXT_WEAK));
            crate::work_ui::my_work(ui, w, Some(url), pending);
            ui.add_space(12.0);
        }
    }
}

/// The My work window: this computer's cases and each server's.
pub fn my_work_window(
    ctx: &egui::Context,
    local: Option<&MyWork>,
    servers: &[(String, String, Option<&MyWork>)],
    pending: &mut Vec<Edit>,
) {
    let mut open = !crate::dialog::escape(ctx);
    crate::dialog::window("My work", ctx)
        .default_width(720.0)
        .resizable(true)
        .show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .max_height(560.0)
                .show(ui, |ui| my_work_body(ui, local, servers, pending));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Close").clicked() {
                    open = false;
                }
                if ui.button("Refresh").clicked() {
                    pending.push(("work.list", json!({ "refresh": true })));
                }
            });
        });
    if !open {
        pending.push(("workflow.my-work", json!({ "close": true })));
    }
}

/// Work, the rail's place: My work across this computer and the servers,
/// filling the window.
pub fn work_page(
    ui: &mut Ui,
    local: Option<&MyWork>,
    servers: &[(String, String, Option<&MyWork>)],
    pending: &mut Vec<Edit>,
) {
    egui::CentralPanel::default().show(ui, |ui| {
        let width = 820.0_f32.min(ui.available_width() - 32.0);
        ui.add_space(24.0);
        ui.horizontal_top(|ui| {
            ui.add_space(((ui.available_width() - width) / 2.0).max(0.0));
            ui.vertical(|ui| {
                ui.set_width(width);
                ui.horizontal(|ui| {
                    ui.heading("My work");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Templates…").clicked() {
                            pending.push(("workflow.templates", json!({})));
                        }
                        if ui.button("Refresh").clicked() {
                            pending.push(("work.list", json!({ "refresh": true })));
                        }
                    });
                });
                ui.weak("Every case handed to you, on this computer and on each signed-in server.");
                ui.add_space(12.0);
                egui::ScrollArea::vertical().show(ui, |ui| {
                    my_work_body(ui, local, servers, pending);
                });
            });
        });
    });
}

/// The Templates window: the list on the left, the chosen template's
/// steps on the right.
pub fn templates_window(ctx: &egui::Context, view: &mut TemplatesView, pending: &mut Vec<Edit>) {
    let mut open = !crate::dialog::escape(ctx);
    crate::dialog::window("Workflow templates", ctx)
        .fixed_size(egui::vec2(900.0, 540.0))
        .show(ctx, |ui| {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(220.0);
                    for (i, t) in view.list.iter().enumerate() {
                        let text = if t.runnable() {
                            RichText::new(&t.name)
                        } else {
                            RichText::new(format!("{} (draft)", t.name))
                        };
                        if ui
                            .selectable_label(view.selected == i, text)
                            .on_hover_text(&t.description)
                            .clicked()
                        {
                            view.selected = i;
                        }
                    }
                });
                ui.separator();
                ui.vertical(|ui| {
                    ui.set_width(640.0);
                    if let Some(t) = view.list.get(view.selected) {
                        template_detail(ui, t);
                    }
                });
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Close").clicked() {
                    open = false;
                }
            });
        });
    if !open {
        pending.push(("workflow.templates", json!({ "close": true })));
    }
}

fn template_detail(ui: &mut Ui, t: &Template) {
    ui.horizontal_wrapped(|ui| {
        ui.heading(&t.name);
        ui.weak(t.key());
        ui.weak(format!("one task per {}", t.unit.id()));
    });
    ui.label(&t.description);
    let missing = t.missing();
    if missing.is_empty() {
        ui.colored_label(tokens::SUCCESS, "Ready to run");
    } else {
        ui.colored_label(
            tokens::WARNING,
            format!(
                "Draft: Patina does not have {} yet, so this can't be run",
                missing.join(", ")
            ),
        );
    }
    ui.add_space(6.0);
    let problems: Vec<_> = t
        .check(&workflow::command_known)
        .into_iter()
        .filter(|p| p.level == "error")
        .collect();
    for p in &problems {
        ui.colored_label(tokens::ERROR, &p.message);
    }
    egui::ScrollArea::vertical()
        .id_salt(("template-steps", &t.id))
        .max_height(400.0)
        .show(ui, |ui| {
            egui::Grid::new(("template-grid", &t.id))
                .num_columns(5)
                .striped(true)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    for h in ["#", "Step", "Who", "Does", "Source"] {
                        ui.label(RichText::new(h).small().color(tokens::TEXT_WEAK));
                    }
                    ui.end_row();
                    let one_line = |ui: &mut Ui, text: RichText| {
                        ui.add(egui::Label::new(text).wrap_mode(egui::TextWrapMode::Extend))
                    };
                    for (i, s) in t.ordered().iter().enumerate() {
                        ui.weak((i + 1).to_string());
                        ui.vertical(|ui| {
                            let r = one_line(ui, RichText::new(s.title()).strong());
                            if !s.help.is_empty() {
                                r.on_hover_text(&s.help);
                            }
                            if !s.needs.is_empty() {
                                one_line(
                                    ui,
                                    RichText::new(format!("after {}", s.needs.join(", ")))
                                        .small()
                                        .color(tokens::TEXT_WEAK),
                                );
                            }
                            if let Some(w) = &s.when {
                                one_line(
                                    ui,
                                    RichText::new(format!("only when {w}"))
                                        .small()
                                        .color(tokens::TEXT_WEAK),
                                );
                            }
                        });
                        one_line(
                            ui,
                            RichText::new(match (&s.role, s.kind) {
                                (Some(r), _) => r.replace('_', " "),
                                (None, k) => kind_label(k).to_owned(),
                            }),
                        );
                        match &s.command {
                            Some(c) if workflow::command_known(c) => {
                                one_line(ui, RichText::new(c).monospace());
                            }
                            Some(c) => {
                                one_line(
                                    ui,
                                    RichText::new(format!("{c} (not built)"))
                                        .monospace()
                                        .color(tokens::WARNING),
                                );
                            }
                            None => {
                                one_line(ui, RichText::new(kind_label(s.kind)));
                            }
                        }
                        let basis = match s.basis.as_str() {
                            "sourced" => RichText::new("From the paper").color(tokens::SUCCESS),
                            "assumed" => RichText::new("Assumed").color(tokens::WARNING),
                            "patina" => RichText::new("Patina").color(tokens::TEXT_SECONDARY),
                            _ => RichText::new(""),
                        };
                        let r = ui.label(basis);
                        if !s.cite.is_empty() {
                            r.on_hover_text(format!("\u{201c}{}\u{201d}", s.cite));
                        }
                        ui.end_row();
                    }
                });
            if !t.sources.is_empty() {
                ui.add_space(8.0);
                ui.label(RichText::new("Sources").small().color(tokens::TEXT_WEAK));
                for s in &t.sources {
                    if s.url.is_empty() {
                        ui.label(&s.title);
                    } else {
                        ui.hyperlink_to(&s.title, &s.url);
                    }
                }
            }
        });
}

/// A run's steps as a strip of boxes: each with its name, who does it and
/// a bar of its slides by state.
pub fn step_strip(ui: &mut Ui, grid: &workflow::RunGrid) {
    ui.horizontal_wrapped(|ui| {
        for (i, h) in grid.steps.iter().enumerate() {
            if i > 0 {
                ui.weak("→");
            }
            let total: usize = h.counts.values().sum();
            let done = h.counts.get(&TaskState::Done).copied().unwrap_or(0)
                + h.counts.get(&TaskState::Skipped).copied().unwrap_or(0);
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(130.0);
                ui.vertical(|ui| {
                    ui.strong(&h.name);
                    ui.weak(match &h.role {
                        Some(r) => r.replace('_', " "),
                        None => h.kind.clone(),
                    });
                    let (rect, resp) =
                        ui.allocate_exact_size(egui::vec2(120.0, 6.0), egui::Sense::hover());
                    let p = ui.painter_at(rect);
                    p.rect_filled(rect, 2.0, tokens::TEXT_WEAK.gamma_multiply(0.25));
                    let mut x = rect.left();
                    for (st, n) in &h.counts {
                        let dx = rect.width() * *n as f32 / total.max(1) as f32;
                        p.rect_filled(
                            egui::Rect::from_min_size(
                                egui::pos2(x, rect.top()),
                                egui::vec2(dx, rect.height()),
                            ),
                            0.0,
                            state_colour(*st),
                        );
                        x += dx;
                    }
                    resp.on_hover_ui(|ui| {
                        for (st, n) in &h.counts {
                            ui.colored_label(state_colour(*st), format!("{n} {}", st.label()));
                            if *st == TaskState::NotHere {
                                ui.weak("Streamed from elsewhere, not a file to copy: download the slide and add the file to make a copy");
                            }
                        }
                    });
                    ui.small(format!("{done} / {total} done"));
                });
            });
        }
    });
}

/// A person's step of a workflow on the open slide, with its sheet.
pub struct Task {
    pub server: String,
    pub project: String,
    pub workflow: String,
    pub workflow_name: String,
    pub slide: String,
    pub step: String,
    pub step_name: String,
    pub help: String,
    pub state: TaskState,
    pub items: Vec<serde_json::Value>,
    /// Answers so far, by item id.
    pub answers: serde_json::Map<String, serde_json::Value>,
    /// Who answered, when it is done.
    pub by: String,
    /// What the run's automatic steps before this one found on the
    /// slide: the step's name, then a line for each result ("Classify
    /// tissue:", "Tumour area: 2.1 mm²").
    pub facts: Vec<String>,
    /// Why it came back, when a reviewer sent it back.
    pub note: String,
    /// The automatic step waiting to be run on this slide, if any.
    pub due: Option<String>,
}

/// The open slide's tasks, and which slide they are for.
#[derive(Default)]
pub struct Tasks {
    pub slide: Option<String>,
    pub list: Vec<Task>,
    /// The example areas on the slide now, for a sheet that asks about
    /// them.
    pub examples: String,
    /// The classes an annotation can have.
    pub classes: Vec<String>,
}

impl Tasks {
    /// Take from the slide what the sheets ask about: its classes, and how
    /// many example areas it has.
    pub fn look_at(&mut self, set: &patina_core::Annotations) {
        self.classes.clear();
        self.classes
            .extend(set.classes().iter().map(|c| c.name.clone()));
        self.examples.clear();
        let Some(classes) = self
            .list
            .iter()
            .flat_map(|t| &t.items)
            .find(|i| i["type"] == "examples")
            .map(|i| workflow::class_list(&i["classes"]))
        else {
            return;
        };
        let mut drafts = 0;
        let mut n = vec![0usize; classes.len()];
        for a in set.all().iter().filter(|a| a.shape.is_area()) {
            // A classifier's map is not an example.
            if a.extra.contains_key("pixelClassifier") {
                continue;
            }
            if let Some(i) = classes.iter().position(|c| a.class.as_ref() == Some(c)) {
                n[i] += 1;
                drafts += usize::from(a.extra.contains_key(patina_core::pixel_classifier::DRAFT));
            }
        }
        let parts: Vec<String> = classes
            .iter()
            .zip(&n)
            .map(|(c, n)| format!("{n} {c}"))
            .collect();
        self.examples = match drafts {
            0 => parts.join(", "),
            d => format!("{}. Still drafts: {d}", parts.join(", ")),
        };
    }

    /// The person's steps of every run on the slide that has an inline
    /// sheet and is open (ready, sent back) or done. `full` are workflow
    /// details as the server returns them (with `grid`).
    pub fn of(
        server: &str,
        project: &str,
        slide: &patina_core::Slide,
        full: &[serde_json::Value],
    ) -> Self {
        let mut list = Vec::new();
        for v in full {
            let Ok(wf) = serde_json::from_value::<patina_core::work::Workflow>(v.clone()) else {
                continue;
            };
            let Some(t) = workflow::template_of(&wf) else {
                continue;
            };
            let states = workflow::slide_states(&t, &wf, slide);
            let due = states
                .iter()
                .filter(|(_, st)| matches!(st, TaskState::Ready | TaskState::Stale))
                .filter_map(|(i, _)| t.step(i))
                .find(|s| s.kind == StepKind::Auto)
                .map(|s| s.title().to_owned());
            for (step, state) in states {
                let Some(s) = t.step(&step) else { continue };
                let items = match s.kind {
                    StepKind::Human => match s.sheet["items"].as_array() {
                        Some(i) => workflow::resolve_items(&t, &wf, i),
                        None => continue,
                    },
                    StepKind::Review => workflow::review_items(),
                    _ => continue,
                };
                if !matches!(
                    state,
                    TaskState::Ready | TaskState::SentBack | TaskState::Stale | TaskState::Done
                ) {
                    continue;
                }
                let rec = workflow::record(slide, &wf.id, &step);
                let facts = t
                    .steps
                    .iter()
                    .take_while(|x| x.id != step)
                    .filter(|x| x.kind == StepKind::Auto)
                    .flat_map(|x| {
                        let Some(r) = workflow::record(slide, &wf.id, &x.id) else {
                            return Vec::new();
                        };
                        let mut lines = workflow::output_lines(&r.outputs);
                        if !lines.is_empty() {
                            lines.insert(0, format!("{}:", x.title()));
                        }
                        if workflow::has_pd_l1_scores(&r.outputs) {
                            lines.push(workflow::PD_L1_NOTE.to_owned());
                        }
                        lines
                    })
                    .collect();
                list.push(Task {
                    server: server.to_owned(),
                    project: project.to_owned(),
                    workflow: wf.id.clone(),
                    workflow_name: wf.name.clone(),
                    slide: slide.id.clone(),
                    step: step.clone(),
                    step_name: s.title().to_owned(),
                    help: s.help.clone(),
                    state,
                    items,
                    answers: rec
                        .as_ref()
                        .map(|r| r.outputs.clone().into_iter().collect())
                        .unwrap_or_default(),
                    note: rec
                        .as_ref()
                        .filter(|r| r.state == TaskState::SentBack)
                        .map(|r| r.note.clone())
                        .unwrap_or_default(),
                    // An agent's answer says so wherever the name shows.
                    by: rec
                        .map(|r| {
                            if r.agent {
                                format!("{} (an agent)", r.by)
                            } else {
                                r.by
                            }
                        })
                        .unwrap_or_default(),
                    facts,
                    due: due.clone(),
                });
            }
        }
        // A run's finished steps stay in view only until its next one
        // opens, so windows do not pile up on each other.
        let open: Vec<String> = list
            .iter()
            .filter(|t| t.state != TaskState::Done)
            .map(|t| t.workflow.clone())
            .collect();
        list.retain(|t| t.state != TaskState::Done || !open.contains(&t.workflow));
        Self {
            slide: Some(slide.id.clone()),
            list,
            examples: String::new(),
            classes: Vec::new(),
        }
    }
}

/// The open slide's workflow tasks, one window each: the sheet's items
/// and Save, which runs `workflow.answer`.
/// `right` is the width of the side panel along the window's right edge,
/// which the windows stay clear of: the PHI decision sheet is there, and a
/// check drawn over it would hide its Sign off.
pub fn tasks_window(ctx: &egui::Context, tasks: &mut Tasks, right: f32, pending: &mut Vec<Edit>) {
    // Kept out of the panel's way, not only opened there: a window stays where
    // it was on the slide before, which may have had no panel (#590).
    let mut free = crate::dialog::room(ctx);
    free.max.x -= right;
    for (i, task) in tasks.list.iter_mut().enumerate() {
        // Each a title's height lower, so that every title shows (#592).
        let down = 80.0 + 40.0 * i as f32;
        crate::dialog::window(format!("{}: {}", task.step_name, task.workflow_name), ctx)
            .pivot(egui::Align2::RIGHT_TOP)
            .default_pos(free.right_top() + egui::vec2(-16.0, down))
            .constrain_to(free)
            .default_width(300.0)
            .resizable(false)
            .show(ctx, |ui| {
                task_sheet(ui, task, &tasks.examples, &tasks.classes, pending)
            });
    }
}

fn task_sheet(
    ui: &mut Ui,
    task: &mut Task,
    examples: &str,
    classes: &[String],
    pending: &mut Vec<Edit>,
) {
    match task.state {
        TaskState::SentBack if !task.note.is_empty() => {
            ui.colored_label(tokens::WARNING, &task.note);
        }
        TaskState::SentBack => {
            ui.colored_label(
                tokens::WARNING,
                "Outside the run's limits: look at it and decide.",
            );
        }
        TaskState::Done => {
            ui.colored_label(tokens::SUCCESS, format!("Done by {}", task.by));
        }
        TaskState::Stale => {
            ui.colored_label(
                tokens::WARNING,
                format!("Measured again since {} answered: check it again.", task.by),
            );
        }
        _ => {}
    }
    if !task.help.is_empty() {
        ui.label(RichText::new(&task.help).color(tokens::TEXT_SECONDARY));
    }
    for f in &task.facts {
        // The name of the step the lines under it are from.
        let heading = f.ends_with(':');
        let text = RichText::new(f).small();
        ui.label(if heading { text.strong() } else { text });
    }
    ui.add_space(4.0);
    let mut missing = Vec::new();
    for item in &task.items {
        let id = item["id"].as_str().unwrap_or_default().to_owned();
        let question = item["question"].as_str().unwrap_or(&id).to_owned();
        let optional = item["optional"].as_bool() == Some(true);
        let options: Vec<String> = item["options"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|o| o.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        ui.label(if optional {
            RichText::new(format!("{question} (optional)"))
        } else {
            RichText::new(&question).strong()
        });
        let cur = task
            .answers
            .get(&id)
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        let options = if item["type"] == "accept-objects" && options.is_empty() {
            workflow::ACCEPT_OBJECTS.map(str::to_owned).to_vec()
        } else {
            options
        };
        // Items the slide answers itself, when the sheet is saved.
        let counted = matches!(
            item["type"].as_str(),
            Some("annotations" | "thresholds" | "examples")
        );
        match item["type"].as_str().unwrap_or_default() {
            "annotations" => {
                let class = item["class"].as_str().unwrap_or("area");
                let want = match (item["min"].as_u64(), item["max"].as_u64()) {
                    (Some(a), Some(b)) => format!("{a} to {b}"),
                    (Some(a), None) => format!("at least {a}"),
                    (None, Some(b)) => format!("at most {b}"),
                    _ => "the".to_owned(),
                };
                ui.label(format!("Draw {want} {class} annotations on the slide."));
                // A new project has only the usual classes (#591).
                if item["class"].is_string()
                    && ui
                        .button(format!("Use class {class}"))
                        .on_hover_text("New shapes get this class")
                        .clicked()
                {
                    if !classes.iter().any(|c| c == class) {
                        let color = crate::annotate::class_color(classes.len());
                        let new = json!({ "name": class, "color": color });
                        pending.push(("objects.add-class", new));
                    }
                    pending.push(("tools.class", json!({ "class": class })));
                }
                if let Some(n) = cur.as_u64() {
                    ui.weak(format!("{n} when last saved"));
                }
            }
            "examples" => {
                ui.label(examples);
            }
            "thresholds" => {
                let markers: Vec<&str> = item["markers"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|m| m.as_str()).collect())
                    .unwrap_or_default();
                ui.label(format!(
                    "Set a threshold for {} in the Gating panel.",
                    markers.join(", ")
                ));
            }
            "choice" | "accept-objects" => {
                ui.horizontal_wrapped(|ui| {
                    for o in &options {
                        if ui.radio(cur.as_str() == Some(o.as_str()), o).clicked() {
                            task.answers.insert(id.clone(), json!(o));
                        }
                    }
                });
            }
            "checklist" => {
                let mut picked: Vec<String> = cur
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                let before = picked.clone();
                ui.horizontal_wrapped(|ui| {
                    for o in &options {
                        let mut on = picked.contains(o);
                        if ui.checkbox(&mut on, o).changed() {
                            if on {
                                picked.push(o.clone());
                            } else {
                                picked.retain(|p| p != o);
                            }
                        }
                    }
                });
                if picked != before {
                    task.answers.insert(id.clone(), json!(picked));
                }
            }
            "number" => {
                let mut n = cur.as_f64().unwrap_or(0.0);
                if ui
                    .add(egui::DragValue::new(&mut n))
                    .accessible_name(&question)
                    .changed()
                {
                    task.answers.insert(id.clone(), json!(n));
                }
            }
            _ => {
                let mut s = cur.as_str().unwrap_or_default().to_owned();
                if ui
                    .add(egui::TextEdit::singleline(&mut s).id_salt(("task-text", &task.step, &id)))
                    .accessible_name(&question)
                    .changed()
                {
                    task.answers.insert(id.clone(), json!(s));
                }
            }
        }
        let answered = match task.answers.get(&id) {
            None | Some(serde_json::Value::Null) => false,
            Some(serde_json::Value::String(s)) => !s.trim().is_empty(),
            Some(serde_json::Value::Array(a)) => !a.is_empty(),
            Some(_) => true,
        };
        if !optional && !answered && !counted {
            missing.push(question);
        }
        ui.add_space(4.0);
    }
    ui.separator();
    if task.state == TaskState::Done
        && let Some(due) = &task.due
    {
        ui.label(format!(
            "Next: {due}, an automatic step. Run it now, or do more slides first and run it once for all of them."
        ));
        if ui
            .add(crate::theme::primary_button("Run automatic steps"))
            .clicked()
        {
            pending.push((
                "workflow.run",
                json!({ "server": task.server, "project": task.project, "workflow": task.workflow }),
            ));
        }
        ui.add_space(4.0);
    }
    ui.horizontal(|ui| {
        let r = ui.add_enabled(missing.is_empty(), egui::Button::new("Save"));
        let r = if missing.is_empty() {
            r
        } else {
            r.on_disabled_hover_text(format!("Answer first: {}", missing.join("; ")))
        };
        if r.clicked() {
            pending.push((
                "workflow.answer",
                json!({
                    "server": task.server,
                    "project": task.project,
                    "workflow": task.workflow,
                    "slide": task.slide,
                    "step": task.step,
                    "answers": task.answers,
                }),
            ));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::kittest::Queryable;

    /// #592: a slide two workflows wait on shows both titles.
    #[test]
    fn two_sheets_do_not_open_in_one_place() {
        let task = |name: &str| Task {
            server: "local".into(),
            project: "p".into(),
            workflow: name.into(),
            workflow_name: name.into(),
            slide: "s".into(),
            step: "check".into(),
            step_name: "Check".into(),
            help: String::new(),
            state: TaskState::Ready,
            items: Vec::new(),
            answers: Default::default(),
            by: String::new(),
            facts: Vec::new(),
            note: String::new(),
            due: None,
        };
        let mut tasks = Tasks {
            list: vec![task("One"), task("Two")],
            ..Default::default()
        };
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(900.0, 700.0))
            .build_ui(move |ui| tasks_window(ui.ctx(), &mut tasks, 0.0, &mut Vec::new()));
        h.run_steps(4);
        let [one, two] = ["Check: One", "Check: Two"].map(|t| h.get_by_label(t).rect());
        // A title bar is about this high.
        assert!(two.min.y - one.min.y >= 36.0, "{one:?} {two:?}");
    }
}
