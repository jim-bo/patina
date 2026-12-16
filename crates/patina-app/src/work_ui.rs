//! My work on the start screen: counts, then one row per case with its
//! slides' progress, what the PHI check found, the stage and a button that
//! opens the next slide to review with its decision sheet. The same list
//! shows for this computer's library and for each server; see
//! [`patina_core::work`].

use egui::{Color32, RichText, Ui};
use patina_api::json;
use patina_core::work::{CaseRow, MyWork, Stage, Summary, WorkItem, Workflow};

use crate::annotate::Edit;
use crate::theme::tokens;

fn stage_colour(s: Stage) -> Color32 {
    match s {
        Stage::Check => tokens::TEXT_WEAK,
        Stage::Review => tokens::ACCENT,
        Stage::SecondLook | Stage::SentBack => tokens::WARNING,
        Stage::SecondCheck => tokens::TEXT_SECONDARY,
        Stage::SignedOff => tokens::SUCCESS,
    }
}

fn count(ui: &mut Ui, n: usize, label: &str, colour: Color32) {
    ui.vertical(|ui| {
        ui.label(
            RichText::new(n.to_string())
                .size(20.0)
                .strong()
                .color(colour),
        );
        ui.label(RichText::new(label).small().color(tokens::TEXT_WEAK));
    });
    ui.add_space(18.0);
}

/// One dot per slide, coloured by stage.
fn dots(ui: &mut Ui, case: &CaseRow) {
    let size = 8.0;
    let gap = 3.0;
    let n = case.slides.len().min(24);
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(n as f32 * (size + gap), size + 4.0),
        egui::Sense::hover(),
    );
    let p = ui.painter_at(rect);
    for (i, s) in case.slides.iter().take(n).enumerate() {
        let c = rect.left_center() + egui::vec2(i as f32 * (size + gap) + size / 2.0, 0.0);
        p.circle_filled(c, size / 2.0, stage_colour(s.stage));
    }
    resp.on_hover_ui(|ui| {
        for s in &case.slides {
            ui.horizontal(|ui| {
                ui.label(&s.name);
                ui.colored_label(stage_colour(s.stage), s.stage.label());
                if let Some(o) = &s.outcome {
                    ui.weak(o.replace('_', " "));
                }
            });
            if let Some(n) = &s.note {
                ui.weak(format!("Note: {n}"));
            }
        }
    });
}

/// The My work list. `server` is the server's URL, or `None` for this
/// computer. Shows nothing when there is no work.
pub fn my_work(ui: &mut Ui, work: &MyWork, server: Option<&str>, pending: &mut Vec<Edit>) {
    if work.items.is_empty() {
        return;
    }
    ui.horizontal(|ui| {
        ui.label(RichText::new("My work").size(tokens::HEADING_SIZE).strong());
        ui.weak(match server {
            Some(_) => "cases assigned to you",
            None => "PHI review of the slides in your projects",
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("Refresh")
                .on_hover_text("Reload My work")
                .clicked()
            {
                pending.push(("work.list", json!({ "refresh": true })));
            }
        });
    });
    ui.add_space(6.0);
    let c = &work.counts;
    ui.horizontal(|ui| {
        if c.sent_back > 0 {
            count(ui, c.sent_back, "sent back to you", tokens::WARNING);
        }
        count(ui, c.to_review, "slides to review", tokens::ACCENT);
        if c.to_check > 0 {
            count(ui, c.to_check, "to second-check", tokens::TEXT_SECONDARY);
        }
        if c.second_look > 0 {
            count(ui, c.second_look, "second looks", tokens::WARNING);
        }
        if c.waiting > 0 {
            count(ui, c.waiting, "waiting for the check", tokens::TEXT_WEAK);
        }
        count(ui, c.done, "signed off", tokens::SUCCESS);
    });
    ui.add_space(8.0);
    let id = ("my-work", server.unwrap_or("local"));
    let show_done_id = ui.scope_id().with((id, "done"));
    let mut show_done: bool = ui.data_mut(|d| d.get_temp(show_done_id).unwrap_or(false));
    let done = work
        .items
        .iter()
        .filter(|i| i.case.stage == Stage::SignedOff)
        .count();
    egui::Grid::new(id)
        .num_columns(6)
        .striped(true)
        .spacing([14.0, 6.0])
        .show(ui, |ui| {
            for h in ["Case", "Project", "Slides", "Found", "Stage", ""] {
                ui.label(RichText::new(h).small().color(tokens::TEXT_WEAK));
            }
            ui.end_row();
            for item in &work.items {
                if item.case.stage == Stage::SignedOff && !show_done {
                    continue;
                }
                row(ui, item, server, pending);
                ui.end_row();
            }
        });
    if done > 0 {
        let label = if show_done {
            "Hide signed-off cases".to_owned()
        } else {
            format!(
                "Show {done} signed-off case{}",
                if done == 1 { "" } else { "s" }
            )
        };
        if ui.small_button(label).clicked() {
            show_done = !show_done;
        }
    }
    ui.data_mut(|d| d.insert_temp(show_done_id, show_done));
}

fn row(ui: &mut Ui, item: &WorkItem, server: Option<&str>, pending: &mut Vec<Edit>) {
    let case = &item.case;
    ui.label(RichText::new(&case.case).strong());
    let mut project = RichText::new(&item.project_name);
    if !item.workflow.is_empty() {
        project = RichText::new(format!("{} · {}", item.project_name, item.workflow_name));
    }
    let r = ui.label(project);
    if !item.protocol.is_empty() {
        r.on_hover_text(&item.protocol);
    }
    ui.horizontal(|ui| {
        dots(ui, &item.case);
        ui.weak(format!("{}/{}", case.done, case.total));
    });
    ui.label(if case.findings == 0 {
        "none".to_owned()
    } else {
        format!(
            "{} finding{}",
            case.findings,
            if case.findings == 1 { "" } else { "s" }
        )
    });
    let second = item.role == patina_core::work::Role::SecondCheck;
    let mut stage = if second {
        format!(
            "Second check for {}",
            case.assignee.as_deref().unwrap_or("a reviewer")
        )
    } else {
        case.stage.label().to_owned()
    };
    if let Some(d) = &item.due
        && case.stage != Stage::SignedOff
    {
        stage = format!("{stage} · due {d}");
    }
    let r = ui.colored_label(stage_colour(case.stage), stage);
    if let Some(n) = case.next.as_ref().and_then(|s| s.note.as_deref())
        && case.stage == Stage::SentBack
    {
        r.on_hover_text(format!("Sent back: {n}"));
    }
    let (label, slide) = match &case.next {
        Some(s) if second => ("Check", Some(s.id.clone())),
        Some(s) => ("Continue", Some(s.id.clone())),
        None => ("Open", case.slides.first().map(|s| s.id.clone())),
    };
    let b = if case.next.is_some() {
        ui.add(crate::theme::primary_button(label))
    } else {
        ui.button(label)
    };
    let b = match &case.next {
        Some(s) => b.on_hover_text(format!("Open {} and its decision sheet", s.name)),
        None => b,
    };
    if b.clicked() {
        let mut args = json!({ "project": item.project, "slide": slide });
        if let Some(s) = server {
            args["server"] = json!(s);
        }
        pending.push(("work.open", args));
    }
}

/// The "Set up review" dialog for a server project, kept in egui's memory
/// under its id while open.
#[derive(Clone, Debug, Default)]
pub struct Setup {
    pub project: String,
    pub project_name: String,
    pub name: String,
    pub reviewers: String,
    pub due: String,
    pub protocol: String,
    pub distribute: bool,
}

impl Setup {
    pub fn new(project: &str, project_name: &str) -> Self {
        Self {
            project: project.to_owned(),
            project_name: project_name.to_owned(),
            name: "PHI review".into(),
            distribute: true,
            ..Default::default()
        }
    }
}

/// Show the dialog if it is open; "Set up" runs `workflow.create`.
pub fn setup_dialog(ctx: &egui::Context, id: egui::Id, server: &str, pending: &mut Vec<Edit>) {
    let Some(Some(mut s)) = ctx.data_mut(|d| d.get_temp::<Option<Setup>>(id)) else {
        return;
    };
    let mut keep = !crate::dialog::escape(ctx);
    crate::dialog::window(format!("Set up review: {}", s.project_name), ctx)
        .resizable(false)
        .show(ctx, |ui| {
            ui.weak("Each reviewer sees their cases on My work. A case is the slides that share a Case value.");
            ui.add_space(6.0);
            egui::Grid::new("workflow-setup-grid")
                .num_columns(2)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Name");
                    ui.text_edit_singleline(&mut s.name);
                    ui.end_row();
                    ui.label("Reviewers");
                    ui.add(
                        egui::TextEdit::singleline(&mut s.reviewers)
                            .hint_text("Logins, separated by commas"),
                    );
                    ui.end_row();
                    ui.label("Due");
                    ui.add(egui::TextEdit::singleline(&mut s.due).hint_text("YYYY-MM-DD (optional)"));
                    ui.end_row();
                    ui.label("Guidance");
                    ui.add(
                        egui::TextEdit::multiline(&mut s.protocol)
                            .desired_rows(3)
                            .hint_text("What reviewers should know (optional)"),
                    );
                    ui.end_row();
                });
            ui.checkbox(&mut s.distribute, "Hand the cases out evenly now");
            ui.add_space(6.0);
            let reviewers: Vec<String> = s
                .reviewers
                .split([',', ' ', ';'])
                .map(str::trim)
                .filter(|r| !r.is_empty())
                .map(str::to_owned)
                .collect();
            let ok = !s.name.trim().is_empty() && (!s.distribute || !reviewers.is_empty());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(ok, crate::theme::primary_button("Set up"))
                    .clicked()
                {
                    let mut args = json!({
                        "server": server,
                        "project": s.project,
                        "name": s.name.trim(),
                        "reviewers": reviewers,
                        "distribute": s.distribute,
                    });
                    if !s.due.trim().is_empty() {
                        args["due"] = json!(s.due.trim());
                    }
                    if !s.protocol.trim().is_empty() {
                        args["protocol"] = json!(s.protocol.trim());
                    }
                    pending.push(("workflow.create", args));
                    keep = false;
                }
                if ui.button("Cancel").clicked() {
                    keep = false;
                }
            });
        });
    ctx.data_mut(|d| d.insert_temp(id, keep.then_some(s)));
}

/// One workflow in the owner's progress window.
#[derive(Clone, Debug)]
pub struct WorkflowProgress {
    pub wf: Workflow,
    pub summary: Summary,
    pub cases: Vec<CaseRow>,
    pub reviewers: Vec<serde_json::Value>,
    /// Each step of the run's template with each slide's state.
    pub grid: Option<patina_core::workflow::RunGrid>,
}

/// The owner's progress window for one server project: its workflows as
/// `workflow.status` returns them in full.
#[derive(Clone, Debug)]
pub struct Progress {
    pub project: String,
    pub name: String,
    pub workflows: Vec<WorkflowProgress>,
}

impl Progress {
    pub fn new(project: &str, name: &str, full: &[serde_json::Value]) -> Self {
        let workflows = full
            .iter()
            .filter_map(|v| {
                Some(WorkflowProgress {
                    wf: serde_json::from_value(v.clone()).ok()?,
                    summary: serde_json::from_value(v["summary"].clone()).unwrap_or_default(),
                    cases: serde_json::from_value(v["case_rows"].clone()).unwrap_or_default(),
                    reviewers: v["reviewer_rows"].as_array().cloned().unwrap_or_default(),
                    grid: serde_json::from_value(v["grid"].clone()).ok(),
                })
            })
            .collect();
        Self {
            project: project.to_owned(),
            name: name.to_owned(),
            workflows,
        }
    }
}

/// A stacked bar of slides per stage.
fn stage_bar(ui: &mut Ui, s: &Summary) {
    let w = ui.available_width().min(520.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 10.0), egui::Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 3.0, tokens::TEXT_WEAK.gamma_multiply(0.25));
    let total = s.slides.max(1) as f32;
    let mut x = rect.left();
    for (stage, n) in &s.counts {
        let dx = rect.width() * *n as f32 / total;
        let r = egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(dx, rect.height()));
        p.rect_filled(r, 0.0, stage_colour(*stage));
        x += dx;
    }
    resp.on_hover_ui(|ui| {
        for (stage, n) in &s.counts {
            ui.colored_label(stage_colour(*stage), format!("{n} {}", stage.label()));
        }
    });
}

/// Show the progress window when it is open. Assigning a case or handing
/// out the unassigned ones runs `workflow.assign` / `workflow.distribute`,
/// and the window reloads.
pub fn progress_window(ctx: &egui::Context, server: &str, p: &Progress, pending: &mut Vec<Edit>) {
    let mut open = !crate::dialog::escape(ctx);
    let args = |extra: serde_json::Value| {
        let mut a = json!({ "server": server, "project": p.project });
        if let (Some(o), Some(e)) = (a.as_object_mut(), extra.as_object()) {
            o.extend(e.clone());
        }
        a
    };
    crate::dialog::window(format!("Review progress: {}", p.name), ctx)
        .default_width(760.0)
        .resizable(true)
        .show(ctx, |ui| {
            // The buttons first, so a long list never pushes them out of
            // the window.
            let row = egui::vec2(ui.available_width(), 24.0);
            ui.allocate_ui_with_layout(
                row,
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    if ui.button("Close").clicked() {
                        open = false;
                    }
                    if ui.button("Reload").clicked() {
                        pending.push(("workflow.progress", args(json!({}))));
                    }
                },
            );
            if p.workflows.is_empty() {
                ui.weak("No review set up yet. Use Set up review… to hand the cases out.");
            }
            egui::ScrollArea::vertical()
                .max_height(560.0)
                .show(ui, |ui| {
                    for w in &p.workflows {
                        workflow_progress(ui, w, &args, pending);
                        ui.add_space(14.0);
                    }
                });
        });
    if !open {
        pending.push(("workflow.progress", args(json!({ "close": true }))));
    }
}

fn workflow_progress(
    ui: &mut Ui,
    w: &WorkflowProgress,
    args: &dyn Fn(serde_json::Value) -> serde_json::Value,
    pending: &mut Vec<Edit>,
) {
    let s = &w.summary;
    ui.horizontal_wrapped(|ui| {
        ui.heading(&w.wf.name);
        if let Some(d) = &w.wf.due {
            ui.weak(format!("due {d}"));
        }
        match w.wf.second_check {
            0 => {}
            1 => {
                ui.weak("second check: every slide");
            }
            n => {
                ui.weak(format!("second check: 1 slide in {n}"));
            }
        }
    });
    ui.horizontal(|ui| {
        count(ui, s.cases, "cases", tokens::TEXT_SECONDARY);
        count(ui, s.slides, "slides", tokens::TEXT_SECONDARY);
        count(ui, s.done, "signed off", tokens::SUCCESS);
        let n = |st| s.counts.get(&st).copied().unwrap_or(0);
        count(
            ui,
            n(Stage::Review) + n(Stage::SecondLook) + n(Stage::SentBack),
            "to review",
            tokens::ACCENT,
        );
        count(
            ui,
            n(Stage::SecondCheck),
            "to second-check",
            tokens::TEXT_SECONDARY,
        );
        count(
            ui,
            n(Stage::Check),
            "waiting for the PHI check",
            tokens::TEXT_WEAK,
        );
        count(ui, s.unassigned, "unassigned", tokens::WARNING);
    });
    stage_bar(ui, s);
    if let Some(g) = &w.grid {
        ui.add_space(6.0);
        ui.label(
            RichText::new(format!("Steps ({})", g.template))
                .small()
                .color(tokens::TEXT_WEAK),
        );
        crate::workflows_ui::step_strip(ui, g);
    }
    ui.add_space(6.0);
    if s.unassigned > 0
        && ui
            .button("Hand out unassigned cases")
            .on_hover_text("Give each unassigned case to the reviewer with the fewest slides")
            .clicked()
    {
        pending.push(("workflow.distribute", args(json!({ "workflow": w.wf.id }))));
    }
    ui.add_space(6.0);
    egui::CollapsingHeader::new(format!("Cases ({})", w.cases.len()))
        .id_salt(("progress-cases", &w.wf.id))
        .default_open(true)
        .show(ui, |ui| {
            egui::Grid::new(("progress-grid", &w.wf.id))
                .num_columns(6)
                .striped(true)
                .spacing([14.0, 5.0])
                .show(ui, |ui| {
                    ui.strong("Case");
                    ui.strong("Reviewer");
                    if w.wf.second_check > 0 {
                        ui.strong("Second check");
                    } else {
                        ui.label("");
                    }
                    ui.strong("Slides");
                    ui.strong("Done");
                    ui.strong("Stage");
                    ui.end_row();
                    for c in &w.cases {
                        ui.label(&c.case);
                        let current = c.assignee.clone().unwrap_or_else(|| "Nobody".into());
                        egui::ComboBox::from_id_salt(("assign", &w.wf.id, &c.case))
                            .selected_text(&current)
                            .width(110.0)
                            .show_ui(ui, |ui| {
                                for r in &w.wf.reviewers {
                                    if ui.selectable_label(Some(r) == c.assignee.as_ref(), r).clicked()
                                        && Some(r) != c.assignee.as_ref()
                                    {
                                        pending.push((
                                            "workflow.assign",
                                            args(json!({ "workflow": w.wf.id, "cases": [c.case], "assignee": r })),
                                        ));
                                    }
                                }
                            });
                        ui.label(c.second_checker.as_deref().unwrap_or(""));
                        dots(ui, c);
                        ui.label(format!("{} / {}", c.done, c.total));
                        ui.colored_label(stage_colour(c.stage), c.stage.label());
                        ui.end_row();
                    }
                });
        });
    egui::CollapsingHeader::new("Reviewers")
        .id_salt(("progress-reviewers", &w.wf.id))
        .default_open(true)
        .show(ui, |ui| {
            egui::Grid::new(("progress-reviewers-grid", &w.wf.id))
                .num_columns(4)
                .spacing([14.0, 5.0])
                .show(ui, |ui| {
                    ui.strong("Reviewer");
                    ui.strong("Cases");
                    ui.strong("Slides");
                    ui.strong("Signed off");
                    ui.end_row();
                    for r in &w.reviewers {
                        ui.label(r["login"].as_str().unwrap_or(""));
                        ui.label(r["cases"].to_string());
                        ui.label(r["slides"].to_string());
                        ui.label(r["done"].to_string());
                        ui.end_row();
                    }
                });
        });
}
