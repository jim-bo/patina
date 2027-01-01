//! My work on the start screen: counts, then one row per case with its
//! slides' progress, what the PHI check found, the stage and a button that
//! opens the next slide to review with its decision sheet. The same list
//! shows for this computer's library and for each server; see
//! [`patina_core::work`].

use egui::{Color32, RichText, Ui};
use patina_api::json;
use patina_core::review_triage::Tier;
use patina_core::work::{CaseRow, MyWork, Stage, Summary, WorkItem, Workflow};
use patina_core::workflow::{RunGrid, TaskState};

use crate::annotate::Edit;
use crate::review_mode::tier_colour;
use crate::theme::tokens;

pub(crate) fn stage_colour(s: Stage) -> Color32 {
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

/// A case's stage in words. Runs other than PHI review wait for their
/// automatic steps, not for the PHI check, and finish rather than sign
/// off.
pub(crate) fn stage_label(item: &WorkItem, stage: Stage) -> &'static str {
    match stage {
        Stage::Check if item.case.slides.iter().any(|s| s.unchecked) => NOT_CHECKED,
        _ if item.template.is_empty() => stage.label(),
        // Nothing is running: it waits for a person.
        Stage::Check if item.case.failed().next().is_some() => "Automatic step failed",
        Stage::Check => "Waiting for automatic steps",
        Stage::Review => "To check",
        Stage::SignedOff => "Done",
        s => s.label(),
    }
}

const NOT_CHECKED: &str = "Not checked for PHI";

/// "2 slides haven't been checked for PHI", and those that can't be here.
pub(crate) fn not_checked(files: usize, streamed: usize) -> String {
    let n = files + streamed;
    let many = |n: usize, one: &str, more: &str| {
        if n == 1 {
            one.to_owned()
        } else {
            more.to_owned()
        }
    };
    let mut t = format!(
        "{n} slide{} been checked for PHI",
        many(n, " hasn't", "s haven't")
    );
    if streamed > 0 {
        t += &match (files, streamed) {
            (0, 1) => ". It is streamed from elsewhere, so it can't be checked here".to_owned(),
            (0, _) => {
                ". They are streamed from elsewhere, so they can't be checked here".to_owned()
            }
            _ => format!(
                ". {streamed} of them {} streamed from elsewhere and can't be checked here",
                many(streamed, "is", "are")
            ),
        };
    }
    t
}

/// The slides of this computer's reviews that were never checked, by
/// project, with the check. Without this line the list reads as complete.
fn unchecked(ui: &mut Ui, work: &MyWork, pending: &mut Vec<Edit>) {
    for u in &work.unchecked {
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(crate::icons::icon(crate::icons::WARNING).color(tokens::WARNING));
            ui.label(format!(
                "{}: {}",
                u.project_name,
                not_checked(u.files.len(), u.streamed.len())
            ));
            if !u.files.is_empty()
                && ui
                    .button("Check for PHI")
                    .accessible_name(format!("Check for PHI: {}", u.project_name))
                    .on_hover_text("Opens the project and checks them in the background. What the check finds comes to My work")
                    .clicked()
            {
                pending.push(("work.open", json!({ "project": u.project })));
                pending.push(("phi.check", json!({ "slides": u.files, "background": true })));
            }
        });
    }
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
                if s.unchecked {
                    ui.colored_label(tokens::WARNING, NOT_CHECKED);
                } else {
                    ui.colored_label(stage_colour(s.stage), s.stage.label());
                }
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
        tasks(ui, work, server, pending);
        agent_notes(ui, work, server, pending);
        return;
    }
    ui.horizontal(|ui| {
        ui.label(RichText::new("My work").size(tokens::HEADING_SIZE).strong());
        ui.weak(match server {
            Some(_) => "cases assigned to you",
            None if work.items.iter().any(|i| !i.template.is_empty()) => {
                "PHI review and other workflows in your projects"
            }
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
    let phi = work.items.iter().any(|i| i.template.is_empty());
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
        if c.unchecked > 0 {
            count(ui, c.unchecked, "not checked for PHI", tokens::WARNING);
        }
        if c.waiting > 0 {
            count(
                ui,
                c.waiting,
                if phi {
                    "waiting for the check"
                } else {
                    "waiting for automatic steps"
                },
                tokens::TEXT_WEAK,
            );
        }
        count(
            ui,
            c.done,
            if phi { "signed off" } else { "done" },
            tokens::SUCCESS,
        );
    });
    unchecked(ui, work, pending);
    clean_sign_off(ui, work, server, pending);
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
    tasks(ui, work, server, pending);
    agent_notes(ui, work, server, pending);
}

/// Slides where agents' findings wait for review or their questions for
/// an answer (Phase 15): one row each, with Open, which opens the slide
/// with its Notes panel.
fn agent_notes(ui: &mut Ui, work: &MyWork, server: Option<&str>, pending: &mut Vec<Edit>) {
    if work.notes.is_empty() {
        return;
    }
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("From agents")
                .size(tokens::HEADING_SIZE)
                .strong(),
        );
        ui.weak("findings to review and questions to answer");
    });
    ui.add_space(4.0);
    egui::Grid::new(("my-agent-notes", server.unwrap_or("local")))
        .num_columns(4)
        .striped(true)
        .spacing([14.0, 6.0])
        .show(ui, |ui| {
            for h in ["Slide", "Project", "Waiting", ""] {
                ui.label(RichText::new(h).small().color(tokens::TEXT_WEAK));
            }
            ui.end_row();
            for n in work.notes.iter().take(50) {
                ui.label(&n.slide_name);
                ui.label(match &n.case {
                    Some(c) => format!("{} · {c}", n.project_name),
                    None => n.project_name.clone(),
                });
                ui.label(n.notes.describe());
                if ui.button("Open").clicked() {
                    let mut args = json!({ "project": n.project, "slide": n.slide, "notes": true });
                    if let Some(s) = server {
                        args["server"] = json!(s);
                    }
                    pending.push(("work.open", args));
                }
                ui.end_row();
            }
        });
    if work.notes.len() > 50 {
        ui.weak(format!("and {} more", work.notes.len() - 50));
    }
}

/// Slides of the person's own cases (not second checks) waiting for
/// review whose check found nothing, and that no agent's triage saw
/// anything on, by project.
pub(crate) fn clean_slides(work: &MyWork) -> Vec<(String, String, Vec<String>)> {
    let mut out: Vec<(String, String, Vec<String>)> = Vec::new();
    for item in &work.items {
        // Only a PHI review signs off a slide with nothing found.
        if item.role != patina_core::work::Role::Review || !item.template.is_empty() {
            continue;
        }
        let ids = item
            .case
            .slides
            .iter()
            .filter(|s| {
                s.stage == Stage::Review
                    && s.findings == 0
                    && !s.stale
                    && !s.withdrawn
                    && s.tier
                        .is_none_or(|t| t == patina_core::review_triage::Tier::None)
            })
            .map(|s| s.id.clone());
        match out.iter_mut().find(|(p, _, _)| *p == item.project) {
            Some((_, _, v)) => v.extend(ids),
            None => out.push((
                item.project.clone(),
                item.project_name.clone(),
                ids.collect(),
            )),
        }
    }
    out.retain(|(_, _, v)| !v.is_empty());
    out
}

/// "Sign off N slides with nothing found", one button per project.
fn clean_sign_off(ui: &mut Ui, work: &MyWork, server: Option<&str>, pending: &mut Vec<Edit>) {
    let groups = clean_slides(work);
    if groups.is_empty() {
        return;
    }
    ui.add_space(6.0);
    for (project, name, ids) in groups {
        ui.horizontal(|ui| {
            let n = ids.len();
            let label = format!(
                "Sign off {n} slide{} with nothing found",
                if n == 1 { "" } else { "s" }
            );
            let b = ui.button(label).on_hover_text(format!(
                "In {name}: the PHI check found nothing on these slides, so their decision sheets are empty. Signing them off certifies each as de-identified, with you as the signer, as signing each off would."
            ));
            if b.clicked() {
                pending.push((
                    "work.sign-off-clean",
                    json!({
                        "server": server.unwrap_or("local"),
                        "project": project,
                        "slides": ids,
                    }),
                ));
            }
            ui.weak(name);
        });
    }
}

/// Checks in other workflows (slide QC, ...) waiting on this person: one
/// row per slide and step, with Open.
/// The page of a scan that a workflow on a server has a person check: the
/// app does not open the scans of a server's archive.
fn scan_page(server: Option<&str>, project: &str, id: &str) -> Option<String> {
    let (study, series) = patina_core::workflow::scan_parts(id)?;
    let server = server?.trim_end_matches('/');
    Some(format!(
        "{server}/app/#/projects/{project}/studies/{study}?series={series}"
    ))
}

fn open_in_browser(ui: &mut Ui, url: &str) {
    let b = ui.button("Open in browser");
    if b.on_hover_text("The scans on a server are checked in the browser")
        .clicked()
    {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
}

fn tasks(ui: &mut Ui, work: &MyWork, server: Option<&str>, pending: &mut Vec<Edit>) {
    // Steps whose case is listed above already have its row (and review
    // mode); only the rest are listed here.
    let listed = |t: &patina_core::workflow::TaskItem| {
        work.items.iter().any(|i| {
            i.workflow == t.workflow
                && i.project == t.project
                && i.case.slides.iter().any(|s| s.id == t.slide)
        })
    };
    let rest: Vec<&patina_core::workflow::TaskItem> =
        work.tasks.iter().filter(|t| !listed(t)).collect();
    if rest.is_empty() {
        return;
    }
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new("Checks").size(tokens::HEADING_SIZE).strong());
        ui.weak("slides waiting on you in other workflows");
    });
    ui.add_space(4.0);
    egui::Grid::new(("my-tasks", server.unwrap_or("local")))
        .num_columns(6)
        .striped(true)
        .spacing([14.0, 6.0])
        .show(ui, |ui| {
            for h in ["Slide", "Case", "Project", "Check", "State", ""] {
                ui.label(RichText::new(h).small().color(tokens::TEXT_WEAK));
            }
            ui.end_row();
            for t in rest.iter().take(50) {
                ui.label(&t.slide_name);
                ui.label(&t.case);
                ui.label(&t.project_name);
                ui.label(format!("{} ({})", t.step_name, t.workflow_name));
                let why = match t.state {
                    TaskState::SentBack => "Outside the run's limits",
                    TaskState::Stale => "Measured again since you answered",
                    _ => "",
                };
                let r =
                    ui.colored_label(crate::workflows_ui::state_colour(t.state), t.state.label());
                if !why.is_empty() {
                    r.on_hover_text(why);
                }
                if let Some(url) = scan_page(server, &t.project, &t.slide) {
                    open_in_browser(ui, &url);
                } else if ui.button("Open").clicked() {
                    let mut args = json!({ "project": t.project, "slide": t.slide });
                    if let Some(s) = server {
                        args["server"] = json!(s);
                    }
                    pending.push(("work.open", args));
                }
                ui.end_row();
            }
        });
    if rest.len() > 50 {
        ui.weak(format!("and {} more", rest.len() - 50));
    }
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
    let found = if !item.template.is_empty() {
        // Other workflows find no PHI; their measurements are on the
        // slide's check.
        String::new()
    } else if case.findings == 0 {
        "none".to_owned()
    } else {
        format!(
            "{} finding{}",
            case.findings,
            if case.findings == 1 { "" } else { "s" }
        )
    };
    // What an agent flagged counts as found too, even where the check
    // saw nothing.
    match case
        .tier
        .filter(|t| item.template.is_empty() && *t != Tier::None)
    {
        Some(t) => {
            ui.horizontal(|ui| {
                if case.findings > 0 {
                    ui.label(found);
                }
                ui.colored_label(tier_colour(t), format!("Agent: {}", t.label()));
            });
        }
        None => {
            ui.label(found);
        }
    }
    let second = item.role == patina_core::work::Role::SecondCheck;
    let mut stage = if second {
        format!(
            "Second check for {}",
            case.assignee.as_deref().unwrap_or("a reviewer")
        )
    } else {
        stage_label(item, case.stage).to_owned()
    };
    if let Some(d) = &item.due
        && case.stage != Stage::SignedOff
    {
        stage = format!("{stage} · due {d}");
    }
    let failed: Vec<String> = case
        .failed()
        .map(|s| format!("{}: {}", s.name, s.problem.as_deref().unwrap_or_default()))
        .collect();
    let mut r = ui.colored_label(stage_colour(case.stage), stage);
    if !failed.is_empty() {
        r = r.on_hover_text(failed.join("\n"));
    }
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
    if let Some(url) = slide
        .as_deref()
        .and_then(|s| scan_page(server, &item.project, s))
    {
        open_in_browser(ui, &url);
        return;
    }
    let b = if case.next.is_some() {
        ui.add(crate::theme::primary_button(label))
    } else {
        ui.button(label)
    };
    let b = match &case.next {
        Some(s) => b.on_hover_text(format!(
            "Open {} and its {} in review mode, with every case of the workflow in a bar along the top",
            s.name,
            if item.template.is_empty() {
                "decision sheet"
            } else {
                "check"
            }
        )),
        None => b,
    };
    if b.clicked() {
        // Review mode: the bar of cases, and moving on after sign-off.
        let mut args = json!({
            "project": item.project,
            "case": case.case,
            "role": item.role,
            "slide": slide,
        });
        if let Some(s) = server {
            args["server"] = json!(s);
        }
        // A library's own PHI review has no workflow id; its runs do.
        if server.is_some() || !item.workflow.is_empty() {
            args["workflow"] = json!(item.workflow);
        }
        pending.push(("work.enter", args));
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
    /// The template the run follows (`phi-review` by default).
    pub template: String,
    /// The run's settings as typed, by name; blank keeps the default.
    pub settings: std::collections::BTreeMap<String, String>,
}

impl Setup {
    /// Set up on a library project: the first workflow other than PHI
    /// review, which the library does without one.
    pub fn local(project: &str, project_name: &str) -> Self {
        let t = patina_core::workflow::offered()
            .into_iter()
            .find(|t| t.runnable() && in_library(&t.id));
        Self {
            project: project.to_owned(),
            project_name: project_name.to_owned(),
            name: t.as_ref().map(|t| t.name.clone()).unwrap_or_default(),
            distribute: false,
            template: t.map(|t| t.id).unwrap_or_default(),
            ..Default::default()
        }
    }

    pub fn new(project: &str, project_name: &str) -> Self {
        Self {
            project: project.to_owned(),
            project_name: project_name.to_owned(),
            name: "PHI review".into(),
            distribute: true,
            template: patina_core::workflow::PHI_REVIEW.into(),
            ..Default::default()
        }
    }
}

/// `min_tumour_mm2` as "Min tumour mm2".
fn setting_label(name: &str) -> String {
    let s = name.replace('_', " ");
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

fn plain(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(a) => a.iter().map(plain).collect::<Vec<_>>().join(", "),
        v => v.to_string(),
    }
}

/// The settings typed in set up, as numbers where the template's setting
/// is a number; blanks are left to the template's defaults.
fn typed_settings(s: &Setup) -> serde_json::Map<String, serde_json::Value> {
    let t = patina_core::workflow::find(&s.template, None);
    let mut out = serde_json::Map::new();
    for (k, v) in &s.settings {
        let v = v.trim();
        if v.is_empty() {
            continue;
        }
        // A setting of a template chosen before is not this run's.
        let Some(spec) = t.as_ref().and_then(|t| t.settings.get(k)) else {
            continue;
        };
        let value = match spec["type"].as_str() {
            Some("number") => v.parse::<f64>().map_or_else(|_| json!(v), |n| json!(n)),
            // A list of markers: "CD8, PD-1, FOXP3".
            Some("markers") => json!(
                v.split(',')
                    .map(str::trim)
                    .filter(|m| !m.is_empty())
                    .collect::<Vec<_>>()
            ),
            _ => json!(v),
        };
        out.insert(k.clone(), value);
    }
    out
}

/// Show the dialog if it is open; "Set up" runs `workflow.create`.
pub fn setup_dialog(ctx: &egui::Context, id: egui::Id, server: &str, pending: &mut Vec<Edit>) {
    let Some(Some(mut s)) = ctx.data_mut(|d| d.get_temp::<Option<Setup>>(id)) else {
        return;
    };
    let mut keep = !crate::dialog::escape(ctx);
    let local = server == "local";
    let title = if local {
        format!("Set up workflow: {}", s.project_name)
    } else {
        format!("Set up review: {}", s.project_name)
    };
    crate::dialog::window(title, ctx)
        .resizable(false)
        .show(ctx, |ui| {
            ui.weak(if local {
                "Its checks come to you on My work, and beside each slide you open."
            } else {
                "Each reviewer sees their cases on My work. A case is the slides that share a Case value."
            });
            ui.add_space(6.0);
            egui::Grid::new("workflow-setup-grid")
                .num_columns(2)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Workflow");
                    let templates: Vec<_> = patina_core::workflow::offered()
                        .into_iter()
                        .filter(|t| t.runnable())
                        .filter(|t| {
                            use patina_core::workflow as wft;
                            match local {
                                true => in_library(&t.id),
                                false => wft::offered_on_server(&t.id, wft::experimental()),
                            }
                        })
                        .collect();
                    let current = templates
                        .iter()
                        .find(|t| t.id == s.template)
                        .map_or_else(|| s.template.clone(), |t| t.name.clone());
                    egui::ComboBox::from_id_salt("workflow-setup-template")
                        .selected_text(current)
                        .show_ui(ui, |ui| {
                            for t in &templates {
                                if ui
                                    .selectable_label(s.template == t.id, &t.name)
                                    .on_hover_text(&t.description)
                                    .clicked()
                                    && s.template != t.id
                                {
                                    // Name the run after its workflow unless
                                    // someone typed a name.
                                    let named = templates.iter().any(|x| x.name == s.name);
                                    if named || s.name.trim().is_empty() {
                                        s.name = t.name.clone();
                                    }
                                    s.template = t.id.clone();
                                }
                            }
                        }).response.accessible_name("Workflow");
                    ui.end_row();
                    let l = ui.label("Name");
                    ui.text_edit_singleline(&mut s.name).labelled_by(l.id);
                    ui.end_row();
                    if let Some(t) = templates.iter().find(|t| t.id == s.template) {
                        for (name, spec) in &t.settings {
                            let label = setting_label(name);
                            let hint = t.setting_default(name).map(|d| plain(&d)).unwrap_or_default();
                            let r = ui.label(&label);
                            if let Some(h) = spec["help"].as_str() {
                                r.on_hover_text(h);
                            }
                            let v = s.settings.entry(name.clone()).or_default();
                            ui.add(egui::TextEdit::singleline(v).hint_text(hint)).accessible_name(&label);
                            ui.end_row();
                        }
                    }
                    if !local {
                        let l = ui.label("Reviewers");
                        ui.add(
                            egui::TextEdit::singleline(&mut s.reviewers)
                                .hint_text("Logins, separated by commas"),
                        ).labelled_by(l.id);
                        ui.end_row();
                    }
                    let l = ui.label("Due");
                    ui.add(egui::TextEdit::singleline(&mut s.due).hint_text("YYYY-MM-DD (optional)")).labelled_by(l.id);
                    ui.end_row();
                    let l = ui.label("Guidance");
                    ui.add(
                        egui::TextEdit::multiline(&mut s.protocol)
                            .desired_rows(3)
                            .hint_text("What reviewers should know (optional)"),
                    ).labelled_by(l.id);
                    ui.end_row();
                });
            if !local {
                ui.checkbox(&mut s.distribute, "Hand the cases out evenly now");
            }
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
                        "template": s.template,
                    });
                    if !s.due.trim().is_empty() {
                        args["due"] = json!(s.due.trim());
                    }
                    if !s.protocol.trim().is_empty() {
                        args["protocol"] = json!(s.protocol.trim());
                    }
                    let settings = typed_settings(&s);
                    if !settings.is_empty() {
                        args["settings"] = json!(settings);
                    }
                    pending.push(("workflow.create", args));
                    keep = false;
                }
                if ui.button("Cancel").clicked() {
                    keep = false;
                }
            });
        });
    ctx.data_mut(|d| {
        d.insert_temp(chosen_id(), keep.then(|| s.template.clone()));
        d.insert_temp(id, keep.then_some(s));
    });
}

fn chosen_id() -> egui::Id {
    egui::Id::unique("workflow-setup-chosen")
}

/// The template chosen in the open dialog, for the guided demos.
#[cfg(not(target_arch = "wasm32"))]
pub fn setup_choice(ctx: &egui::Context) -> Option<String> {
    ctx.data(|d| d.get_temp::<Option<String>>(chosen_id()))
        .flatten()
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
    /// Shown in the project's Workflows tab rather than a window.
    pub docked: bool,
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
            docked: false,
        }
    }
}

/// A slide is finished when no step is waiting on anything or anyone.
fn slide_finished(s: &patina_core::workflow::GridSlide) -> bool {
    !s.states.iter().any(|st| {
        matches!(
            st,
            TaskState::Waiting
                | TaskState::Ready
                | TaskState::Running
                | TaskState::Unsure
                | TaskState::SentBack
                | TaskState::Stale
        )
    })
}

/// Where a slide is: its first step still open, else done.
fn slide_step(g: &RunGrid, s: &patina_core::workflow::GridSlide) -> Option<(String, TaskState)> {
    s.states
        .iter()
        .zip(&g.steps)
        .find(|(st, _)| !st.finished() && **st != TaskState::Failed)
        .map(|(st, h)| (h.name.clone(), *st))
}

/// One dot per slide of a run's case, coloured by where it is.
fn step_dots(ui: &mut Ui, g: &RunGrid, c: &patina_core::workflow::GridCase) {
    let size = 8.0;
    let gap = 3.0;
    let n = c.slides.len().min(24);
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(n as f32 * (size + gap), size + 4.0),
        egui::Sense::hover(),
    );
    let p = ui.painter_at(rect);
    for (i, s) in c.slides.iter().take(n).enumerate() {
        let st = slide_step(g, s).map_or(TaskState::Done, |(_, st)| st);
        let centre = rect.left_center() + egui::vec2(i as f32 * (size + gap) + size / 2.0, 0.0);
        p.circle_filled(centre, size / 2.0, crate::workflows_ui::state_colour(st));
    }
    resp.on_hover_ui(|ui| {
        for s in &c.slides {
            ui.horizontal(|ui| {
                ui.label(&s.name);
                match slide_step(g, s) {
                    Some((name, st)) => {
                        ui.colored_label(
                            crate::workflows_ui::state_colour(st),
                            format!("{name}: {}", st.label()),
                        );
                    }
                    None => {
                        ui.colored_label(tokens::SUCCESS, "Done");
                    }
                }
            });
        }
    });
}

/// A run's case as one label: the step its least advanced slide is at.
fn case_step(g: &RunGrid, c: &patina_core::workflow::GridCase) -> (String, Color32) {
    let open: Vec<(String, TaskState)> = c.slides.iter().filter_map(|s| slide_step(g, s)).collect();
    match open
        .iter()
        .find(|(_, st)| matches!(st, TaskState::SentBack | TaskState::Unsure))
        .or(open.first())
    {
        Some((name, st)) => (
            format!("{name}: {}", st.label()),
            crate::workflows_ui::state_colour(*st),
        ),
        None => ("Done".into(), tokens::SUCCESS),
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
    // Shown in the project's Workflows tab instead.
    if p.docked {
        return;
    }
    let mut open = !crate::dialog::escape(ctx);
    let title = if server == "local" {
        format!("Workflow progress: {}", p.name)
    } else {
        format!("Review progress: {}", p.name)
    };
    // Hung below the top of the window and no taller than it: centred, a
    // tall window reached up into the title bar, where a click on Close
    // dragged the window instead (macOS's draggable strip).
    let screen = ctx.content_rect();
    let height = (screen.height() - 160.0).clamp(240.0, 640.0);
    let mut x_open = true;
    egui::Window::new(title)
        .collapsible(false)
        .open(&mut x_open)
        .anchor(egui::Align2::CENTER_TOP, [0.0, 70.0])
        .default_width(780.0_f32.min(screen.width() - 40.0))
        .default_height(height)
        .max_height(height)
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
                        pending.push(("workflow.progress", progress_args(server, p, json!({}))));
                    }
                },
            );
            egui::ScrollArea::vertical()
                .max_height(height - 80.0)
                .show(ui, |ui| progress_list(ui, server, p, pending));
        });
    if !open || !x_open {
        pending.push((
            "workflow.progress",
            progress_args(server, p, json!({ "close": true })),
        ));
    }
}

fn progress_args(server: &str, p: &Progress, extra: serde_json::Value) -> serde_json::Value {
    let mut a = json!({ "server": server, "project": p.project });
    if let (Some(o), Some(e)) = (a.as_object_mut(), extra.as_object()) {
        o.extend(e.clone());
    }
    a
}

/// Whether a project of this computer offers **Set up workflow…**. The
/// library does PHI review without a run, so there is nothing to set up
/// until other templates are offered.
pub fn can_set_up() -> bool {
    patina_core::workflow::offered()
        .iter()
        .any(|t| t.runnable() && in_library(&t.id))
}

/// Whether a template is one for the projects of this computer.
fn in_library(id: &str) -> bool {
    use patina_core::workflow as wft;
    wft::offered_in_library(id, wft::experimental())
}

/// The workflows, one after another.
fn progress_list(ui: &mut Ui, server: &str, p: &Progress, pending: &mut Vec<Edit>) {
    let args = |extra: serde_json::Value| progress_args(server, p, extra);
    if p.workflows.is_empty() {
        ui.weak(if server == "local" && !can_set_up() {
            "No workflow set up yet."
        } else if server == "local" {
            "No workflow set up yet. Use Set up workflow… in Details to run one on this project's slides."
        } else {
            "No review set up yet. Use Set up review… to hand the cases out."
        });
    }
    for w in &p.workflows {
        workflow_progress(ui, w, &args, pending);
        ui.add_space(14.0);
    }
}

/// The progress inside a page (a project's Workflows tab), with Reload.
pub fn progress_body(ui: &mut Ui, server: &str, p: &Progress, pending: &mut Vec<Edit>) {
    if ui.button("Reload").clicked() {
        pending.push((
            "workflow.progress",
            progress_args(server, p, json!({ "docked": true })),
        ));
    }
    ui.add_space(6.0);
    progress_list(ui, server, p, pending);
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
    let phi = w.wf.template == patina_core::workflow::PHI_REVIEW;
    if phi {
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
    } else if let Some(g) = &w.grid {
        let slides: Vec<&patina_core::workflow::GridSlide> =
            g.cases.iter().flat_map(|c| &c.slides).collect();
        let done = slides.iter().filter(|x| slide_finished(x)).count();
        let to_do = slides
            .iter()
            .filter(|x| {
                x.states.iter().zip(&g.steps).any(|(st, h)| {
                    h.kind == "human" && matches!(st, TaskState::Ready | TaskState::SentBack)
                })
            })
            .count();
        ui.horizontal(|ui| {
            count(ui, g.cases.len(), "cases", tokens::TEXT_SECONDARY);
            let scans = g.steps.iter().any(|h| h.on == "scan");
            let what = if scans { "scans" } else { "slides" };
            count(ui, slides.len(), what, tokens::TEXT_SECONDARY);
            count(ui, done, "done", tokens::SUCCESS);
            count(ui, to_do, "for a person to check", tokens::ACCENT);
            count(ui, s.unassigned, "unassigned", tokens::WARNING);
        });
    }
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
    let ready_auto = w.grid.as_ref().is_some_and(|g| {
        g.steps
            .iter()
            .any(|h| h.kind == "auto" && h.counts.get(&TaskState::Ready).is_some_and(|n| *n > 0))
    });
    if ready_auto
        && ui
            .button("Run automatic steps")
            .on_hover_text("Run the steps Patina does itself (slide QC; on a server the PHI check, and outlining and measuring scans too) on the slides or scans where they are ready")
            .clicked()
    {
        pending.push(("workflow.run", args(json!({ "workflow": w.wf.id }))));
    }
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
                        // Nobody to hand it to (a library project's run).
                        if w.wf.reviewers.is_empty() {
                            ui.label(&current);
                        } else {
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
                            }).response.accessible_name(format!("Reviewer for {}", c.case));
                        }
                        ui.label(c.second_checker.as_deref().unwrap_or(""));
                        let run_case = w
                            .grid
                            .as_ref()
                            .filter(|_| !phi)
                            .and_then(|g| g.cases.iter().find(|x| x.case == c.case).map(|x| (g, x)));
                        match run_case {
                            Some((g, gc)) => {
                                step_dots(ui, g, gc);
                                let done = gc.slides.iter().filter(|x| slide_finished(x)).count();
                                ui.label(format!("{done} / {}", gc.slides.len()));
                                let (label, colour) = case_step(g, gc);
                                ui.colored_label(colour, label);
                            }
                            None => {
                                dots(ui, c);
                                ui.label(format!("{} / {}", c.done, c.total));
                                ui.colored_label(stage_colour(c.stage), c.stage.label());
                            }
                        }
                        ui.end_row();
                    }
                });
        });
    if !phi {
        return;
    }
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
