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
}

/// The Templates window: the built-in templates and the one shown.
pub struct TemplatesView {
    pub list: Vec<Template>,
    pub selected: usize,
}

impl TemplatesView {
    /// Every built-in template, showing `select` (an id) when given.
    pub fn new(select: Option<&str>) -> Result<Self, String> {
        let list = workflow::builtin();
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
            let empty = local.is_none_or(|w| w.items.is_empty())
                && servers
                    .iter()
                    .all(|(_, _, w)| w.is_none_or(|w| w.items.is_empty()));
            egui::ScrollArea::vertical()
                .max_height(560.0)
                .show(ui, |ui| {
                    if empty {
                        ui.weak(
                            "Nothing to do. Cases show here when a project's slides have been \
                         through the PHI check, or when someone hands you cases in a workflow \
                         on a server.",
                        );
                    }
                    if let Some(w) = local.filter(|w| !w.items.is_empty()) {
                        ui.label(RichText::new("This computer").color(tokens::TEXT_WEAK));
                        crate::work_ui::my_work(ui, w, None, pending);
                        ui.add_space(12.0);
                    }
                    for (url, name, w) in servers {
                        if let Some(w) = w.filter(|w| !w.items.is_empty()) {
                            ui.label(RichText::new(name).color(tokens::TEXT_WEAK));
                            crate::work_ui::my_work(ui, w, Some(url), pending);
                            ui.add_space(12.0);
                        }
                    }
                });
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
                        }
                    });
                    ui.small(format!("{done} / {total} done"));
                });
            });
        }
    });
}
