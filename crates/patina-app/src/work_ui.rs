//! My work on the start screen: counts, then one row per case with its
//! slides' progress, what the PHI check found, the stage and a button that
//! opens the next slide to review with its decision sheet. The same list
//! shows for this computer's library and for each server; see
//! [`patina_core::work`].

use egui::{Color32, RichText, Ui};
use patina_api::json;
use patina_core::work::{MyWork, Stage, WorkItem};

use crate::annotate::Edit;
use crate::theme::tokens;

fn stage_colour(s: Stage) -> Color32 {
    match s {
        Stage::Check => tokens::TEXT_WEAK,
        Stage::Review => tokens::ACCENT,
        Stage::SecondLook => tokens::WARNING,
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
fn dots(ui: &mut Ui, item: &WorkItem) {
    let size = 8.0;
    let gap = 3.0;
    let n = item.case.slides.len().min(24);
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(n as f32 * (size + gap), size + 4.0),
        egui::Sense::hover(),
    );
    let p = ui.painter_at(rect);
    for (i, s) in item.case.slides.iter().take(n).enumerate() {
        let c = rect.left_center() + egui::vec2(i as f32 * (size + gap) + size / 2.0, 0.0);
        p.circle_filled(c, size / 2.0, stage_colour(s.stage));
    }
    resp.on_hover_ui(|ui| {
        for s in &item.case.slides {
            ui.horizontal(|ui| {
                ui.label(&s.name);
                ui.colored_label(stage_colour(s.stage), s.stage.label());
            });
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
        count(ui, c.to_review, "slides to review", tokens::ACCENT);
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
        dots(ui, item);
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
    let mut stage = case.stage.label().to_owned();
    if let Some(d) = &item.due
        && case.stage != Stage::SignedOff
    {
        stage = format!("{stage} · due {d}");
    }
    ui.colored_label(stage_colour(case.stage), stage);
    let (label, slide) = match &case.next {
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
