//! A project's tabs: Slides, Summary, Patients, Results, Figures, Studies, Workflows and
//! Details, so everything made from a project's slides is found inside
//! the project (navigation slice 2).
//!
//! The Slides tab is the browser itself ([`crate::project_ui::browser`]);
//! the others are drawn here. Switching tab is `go.projects {tab}`, so an
//! agent and the keyboard reach the same places as a click.

use egui::{RichText, Ui};
use patina_api::{Value, json};
use patina_core::project::{SOURCE_PHI, SOURCE_READER, SOURCE_USER, Slide};

use crate::annotate::Edit;
use crate::project::Session;

/// One tab of a project.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Slides,
    Scans,
    Summary,
    Patients,
    Results,
    Figures,
    Studies,
    Workflows,
    Details,
}

impl Tab {
    pub const ALL: [Tab; 9] = [
        Tab::Slides,
        Tab::Scans,
        Tab::Summary,
        Tab::Patients,
        Tab::Results,
        Tab::Figures,
        Tab::Studies,
        Tab::Workflows,
        Tab::Details,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Tab::Slides => "slides",
            Tab::Scans => "scans",
            Tab::Summary => "summary",
            Tab::Patients => "patients",
            Tab::Results => "results",
            Tab::Figures => "figures",
            Tab::Studies => "studies",
            Tab::Workflows => "workflows",
            Tab::Details => "details",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Tab::Slides => "Slides",
            Tab::Scans => "Scans",
            Tab::Summary => "Summary",
            Tab::Patients => "Patients",
            Tab::Results => "Results",
            Tab::Figures => "Figures",
            Tab::Studies => "Studies",
            Tab::Workflows => "Workflows",
            Tab::Details => "Details",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Tab::Slides => "The project's slides, with filters, datasets and tags",
            Tab::Scans => "The CT, MRI and other scans in the project's archive",
            Tab::Summary => {
                "How many patients have each age, stage or other value, and how long they lived"
            }
            Tab::Patients => "The project's patients, with a page for each",
            Tab::Results => "Numbers that analysis and checks wrote on each slide",
            Tab::Figures => "Figures made from this project's slides",
            Tab::Studies => "Reader studies that use this project's slides",
            Tab::Workflows => "How far this project's workflows have got",
            Tab::Details => "Name, where it lives, and adding or importing slides",
        }
    }

    pub fn parse(s: &str) -> Option<Tab> {
        Tab::ALL.into_iter().find(|t| t.id() == s)
    }

    /// The tabs a session has. The slide library is not a project: it has
    /// no figures, studies or workflows of its own, and its patients are
    /// those of all its projects.
    pub fn of(p: &Session) -> &'static [Tab] {
        if p.library_view {
            &[
                Tab::Slides,
                Tab::Summary,
                Tab::Patients,
                Tab::Results,
                Tab::Details,
            ]
        } else if p.is_remote() && cfg!(not(target_arch = "wasm32")) {
            &Tab::ALL
        } else {
            // Only a server keeps scans.
            &[
                Tab::Slides,
                Tab::Summary,
                Tab::Patients,
                Tab::Results,
                Tab::Figures,
                Tab::Studies,
                Tab::Workflows,
                Tab::Details,
            ]
        }
    }
}

/// A kept figure that shows this project's slides.
#[derive(Clone, Debug)]
pub struct FigureRow {
    pub name: String,
    pub path: String,
    pub panels: usize,
    /// The project's slides it shows, by name.
    pub slides: Vec<String>,
}

/// What the tabs show that the session itself doesn't hold. Loaded when a
/// tab is chosen (`go.projects {tab}`), not every frame.
#[derive(Default)]
pub struct TabData {
    /// The project these were loaded for.
    pub project: String,
    pub figures: Option<Result<Vec<FigureRow>, String>>,
    pub studies: Option<Result<Vec<Value>, String>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub scans: Option<Result<Vec<crate::scans::Scan>, String>>,
    /// Why the workflows could not be loaded.
    pub workflows_error: Option<String>,
}

/// The tab strip across the top of a project.
pub fn strip(ui: &mut Ui, p: &Session, pending: &mut Vec<Edit>) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for &t in Tab::of(p) {
            let on = p.ui.tab == t;
            let text = RichText::new(t.label()).size(14.0);
            let r = ui
                .selectable_label(on, if on { text.strong() } else { text })
                .on_hover_text(t.about());
            if r.clicked() && !on {
                pending.push(("go.projects", json!({ "tab": t.id() })));
            }
        }
    });
}

/// Draw a tab other than Slides. `progress` is this project's workflow
/// progress, with the server it came from ("local" for the library).
pub fn page(
    ui: &mut Ui,
    p: &mut Session,
    data: &TabData,
    progress: Option<(&str, &crate::work_ui::Progress)>,
    pending: &mut Vec<Edit>,
) {
    // This one scrolls by itself, under its headings.
    if p.ui.tab == Tab::Patients {
        crate::patients_ui::patients(ui, p, pending);
        return;
    }
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(6.0);
            match p.ui.tab {
                Tab::Slides | Tab::Patients => {}
                #[cfg(not(target_arch = "wasm32"))]
                Tab::Scans => scans(ui, p, data, pending),
                #[cfg(target_arch = "wasm32")]
                Tab::Scans => {}
                Tab::Summary => crate::patients_ui::summary(ui, p, pending),
                Tab::Results => results(ui, p, pending),
                Tab::Figures => figures(ui, p, data, pending),
                Tab::Studies => studies(ui, p, data, pending),
                Tab::Workflows => workflows(ui, p, data, progress, pending),
                Tab::Details => {
                    ui.set_max_width(560.0);
                    crate::project_ui::project_details(ui, p, pending);
                }
            }
        });
}

fn intro(ui: &mut Ui, tab: Tab, text: &str) {
    ui.heading(tab.label());
    ui.weak(text);
    ui.add_space(8.0);
}

// ------------------------------------------------------------- results

/// Sources a person typed or imported, or that are records of a review
/// rather than measurements: not results.
fn is_result_source(source: &str) -> bool {
    !(source.is_empty()
        || source == SOURCE_USER
        || source == SOURCE_READER
        || source == SOURCE_PHI
        || source == "person"
        || source == "mcp"
        || source == "csv"
        // What a public dataset says of its slides.
        || source.starts_with("catalog:")
        || source == patina_core::review::SOURCE
        || source == patina_core::workflow::SOURCE
        || source.starts_with("import"))
}

/// The result columns: every (source, key) any slide has, in first-seen
/// order within each source, sources sorted.
pub fn result_columns(slides: &[Slide]) -> Vec<(String, String)> {
    let mut cols: Vec<(String, String)> = Vec::new();
    for s in slides {
        for kv in &s.metadata {
            if is_result_source(&kv.source)
                && !cols
                    .iter()
                    .any(|(src, k)| *src == kv.source && *k == kv.key)
            {
                cols.push((kv.source.clone(), kv.key.clone()));
            }
        }
    }
    cols.sort_by(|a, b| a.0.cmp(&b.0));
    cols
}

fn results(ui: &mut Ui, p: &mut Session, pending: &mut Vec<Edit>) {
    intro(
        ui,
        Tab::Results,
        "What analysis, checks and workflows wrote on each slide: slide QC, pixel classifier areas, scores. Typed metadata stays in the Slides tab.",
    );
    let cols = result_columns(&p.slides);
    if cols.is_empty() {
        ui.add_space(12.0);
        ui.label("No results yet.");
        ui.weak("Run slide QC, a pixel classifier or a workflow's automatic steps on this project's slides, and their numbers appear here, one row per slide.");
        return;
    }
    let rows: Vec<&Slide> = p
        .slides
        .iter()
        .filter(|s| s.metadata.iter().any(|kv| is_result_source(&kv.source)))
        .collect();
    ui.horizontal(|ui| {
        ui.weak(format!(
            "{} of {} slides have results. Double-click a row to open the slide.",
            rows.len(),
            p.slides.len()
        ));
        // Copying shows nothing by itself, so the button says it for a while.
        let id = ui.scope_id().with("copied");
        let now = ui.input(|i| i.time);
        let copied = ui.data(|d| d.get_temp::<f64>(id));
        let copied = copied.is_some_and(|at| now - at < 3.0);
        let copy = ui.button(if copied { "Copied" } else { "Copy table" });
        let copy = copy.on_hover_text("To paste into a spreadsheet: a row for each slide");
        if copy.clicked() {
            ui.ctx().copy_text(as_text(&rows, &cols));
            ui.data_mut(|d| d.insert_temp(id, now));
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs(3));
        }
    });
    let mut methods: Vec<&str> = cols
        .iter()
        .filter_map(|(src, _)| src.strip_prefix("method:"))
        .collect();
    methods.dedup();
    if !methods.is_empty() {
        ui.weak(format!(
            "From an outside method ({}): the output of a model, not a finding. It ran with the \
             method's own settings where a column names no others. What the numbers can't tell, \
             and whether someone checked them, is with the method's layers on each slide.",
            methods.join(", ")
        ));
    }
    ui.add_space(4.0);
    egui::ScrollArea::horizontal().show(ui, |ui| {
        egui::Grid::new("project-results")
            .striped(true)
            .spacing([14.0, 4.0])
            .show(ui, |ui| {
                ui.strong("Slide");
                for (src, key) in &cols {
                    ui.strong(key)
                        .on_hover_text(match src.strip_prefix("method:") {
                            Some(m) => {
                                format!("Written by the outside method {m}. Nobody has checked it")
                            }
                            None => format!("Written by {src}"),
                        });
                }
                ui.end_row();
                for s in &rows {
                    let r = ui.add(
                        egui::Label::new(&s.name)
                            .wrap_mode(egui::TextWrapMode::Extend)
                            .sense(egui::Sense::click()),
                    );
                    if r.double_clicked() {
                        pending.push(("project.open-slide", json!({ "slide": s.id.to_string() })));
                    }
                    r.on_hover_text("Double-click to open");
                    for (src, key) in &cols {
                        let v = s
                            .metadata
                            .iter()
                            .find(|kv| kv.source == *src && kv.key == *key)
                            .map(|kv| short(&kv.value));
                        ui.label(v.unwrap_or_default());
                    }
                    ui.end_row();
                }
            });
    });
}

/// The results as they were written, in columns parted by tabs.
fn as_text(rows: &[&Slide], cols: &[(String, String)]) -> String {
    let cell = |s: &str| s.replace(['\t', '\n', '\r'], " ");
    let mut out = String::from("Slide\tSlide id");
    for (src, key) in cols {
        out += &format!("\t{} ({})", cell(key), cell(src));
    }
    for s in rows {
        out += &format!("\n{}\t{}", cell(&s.name), cell(&s.id));
        for (src, key) in cols {
            let mut kv = s.metadata.iter();
            let v = kv.find(|kv| kv.source == *src && kv.key == *key);
            out.push('\t');
            out += &v.map(|kv| cell(&kv.value)).unwrap_or_default();
        }
    }
    out
}

/// Numbers to a few significant places; text as it is.
fn short(v: &str) -> String {
    match v.parse::<f64>() {
        Ok(n) if v.contains('.') => crate::project_ui::short_number(n),
        _ => v.to_owned(),
    }
}

// ------------------------------------------------------------- figures

/// The kept figures made in this project, or that show any of its slides
/// (by project slide id or by the slide's URI).
#[cfg(not(target_arch = "wasm32"))]
pub fn figures_of(
    kept: Vec<(patina_figure::Figure, String)>,
    project: &str,
    slides: &[Slide],
) -> Vec<FigureRow> {
    kept.into_iter()
        .filter_map(|(f, path)| {
            let mut names: Vec<String> = Vec::new();
            for panel in &f.panels {
                let hit = slides.iter().find(|s| {
                    panel.slide.id.as_deref() == Some(s.id.as_str()) || panel.slide.uri == s.uri
                });
                if let Some(s) = hit
                    && !names.contains(&s.name)
                {
                    names.push(s.name.clone());
                }
            }
            let mine = f.project.as_deref() == Some(project);
            (mine || !names.is_empty()).then(|| FigureRow {
                name: f.name.clone(),
                path,
                panels: f.panels.len(),
                slides: names,
            })
        })
        .collect()
}

fn figures(ui: &mut Ui, p: &Session, data: &TabData, pending: &mut Vec<Edit>) {
    intro(
        ui,
        Tab::Figures,
        "Multipanel figures with panels from this project's slides. Open one to change it or export it again.",
    );
    if cfg!(target_arch = "wasm32") {
        ui.label("Figures are made in the desktop app.");
        return;
    }
    let new = ui
        .button("New figure")
        .on_hover_text("Start an empty figure; add panels from the open slide in Figure mode");
    if new.clicked() {
        pending.push((
            "figure.new",
            json!({ "name": format!("{} figure", p.info.name) }),
        ));
        pending.push(("figure.mode", json!({})));
    }
    ui.add_space(8.0);
    match &data.figures {
        None => {
            ui.spinner();
        }
        Some(Err(e)) => {
            ui.colored_label(crate::theme::tokens::ERROR, e);
        }
        Some(Ok(rows)) if rows.is_empty() => {
            ui.label("No figures use this project's slides yet.");
            ui.weak("Open a slide, then View > Figure mode, and add the view as a panel.");
        }
        Some(Ok(rows)) => {
            egui::Grid::new("project-figures")
                .striped(true)
                .spacing([14.0, 6.0])
                .show(ui, |ui| {
                    ui.strong("Figure");
                    ui.strong("Panels");
                    ui.strong("Slides");
                    ui.label("");
                    ui.end_row();
                    for f in rows {
                        ui.label(&f.name).on_hover_text(&f.path);
                        ui.label(f.panels.to_string());
                        ui.label(f.slides.join(", "));
                        if ui.button("Open").clicked() {
                            pending.push(("figure.open", json!({ "path": f.path })));
                        }
                        ui.end_row();
                    }
                });
        }
    }
}

// ------------------------------------------------------------- studies

fn studies(ui: &mut Ui, p: &Session, data: &TabData, pending: &mut Vec<Edit>) {
    intro(
        ui,
        Tab::Studies,
        "A reader study asks several readers the same questions about this project's slides, blinded, so their answers can be compared. You read your cases from Work.",
    );
    let Some(server) = p.server_url.clone() else {
        ui.label("Reader studies run on a server project.");
        ui.weak(
            "Publish this project to a server, or open a server project from Home, to set one up.",
        );
        return;
    };
    if cfg!(target_arch = "wasm32") {
        ui.label("Reader studies open in the desktop app.");
        return;
    }
    match &data.studies {
        None => {
            ui.spinner();
        }
        Some(Err(e)) => {
            ui.colored_label(crate::theme::tokens::ERROR, e);
        }
        Some(Ok(list)) if list.is_empty() => {
            ui.label("No reader studies use this project.");
            ui.weak(
                "A coordinator sets one up on the server; readers then find their cases in Work.",
            );
        }
        Some(Ok(list)) => {
            egui::Grid::new("project-studies")
                .striped(true)
                .spacing([14.0, 6.0])
                .show(ui, |ui| {
                    for h in ["Study", "Status", "Cases", "Readers", ""] {
                        ui.strong(h);
                    }
                    ui.end_row();
                    for s in list {
                        let text = |k: &str| match &s[k] {
                            Value::String(v) => v.clone(),
                            Value::Null => String::new(),
                            v => v.to_string(),
                        };
                        ui.label(text("title"));
                        ui.label(text("status"));
                        ui.label(text("cases"));
                        ui.label(text("readers"));
                        if ui.button("Open").clicked() {
                            pending.push((
                                "study.open",
                                json!({ "server": server, "study": text("id") }),
                            ));
                        }
                        ui.end_row();
                    }
                });
        }
    }
}

/// The scans in the project's archive, patient by patient.
#[cfg(not(target_arch = "wasm32"))]
fn scans(ui: &mut Ui, p: &Session, data: &TabData, pending: &mut Vec<Edit>) {
    intro(
        ui,
        Tab::Scans,
        "CT, MRI and other scans stored with this project. Open one to outline findings on it, and to find a lesion again on the patient's next CT.",
    );
    let list = match &data.scans {
        None => return drop(ui.spinner()),
        Some(Err(e)) => return drop(ui.colored_label(crate::theme::tokens::ERROR, e)),
        Some(Ok(list)) if list.is_empty() => {
            ui.label("This project has no scans.");
            ui.weak("They are sent to the server by a scanner, a PACS or another DICOM program.");
            return;
        }
        Some(Ok(list)) => list,
    };
    // A Patient ID that no slide here carries is not shown.
    let known = |id: &str| {
        p.slides
            .iter()
            .any(|s| s.value(patina_core::setup::CASE_KEY) == Some(id))
    };
    let mut groups: Vec<&[crate::scans::Scan]> = list
        .chunk_by(|a, b| a.patient == b.patient && !a.patient.is_empty())
        .collect();
    groups.sort_by_key(|g| !known(&g[0].patient));
    for (n, of) in groups.into_iter().enumerate() {
        ui.add_space(8.0);
        ui.strong(if known(&of[0].patient) {
            of[0].patient.clone()
        } else {
            format!("Patient {}", n + 1)
        });
        for s in of {
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                if ui.button("Open").clicked() {
                    pending.push((
                        "series.open",
                        json!({ "server": p.server_url, "project": p.id, "study": s.study }),
                    ));
                }
                ui.label(format!("{} · {}", s.label, s.name));
                ui.weak(&s.detail);
            });
        }
    }
}

/// The studies a server lists that use this project. Only a study's
/// coordinator is told its project, so a reader's studies don't show here.
#[cfg(not(target_arch = "wasm32"))]
pub fn studies_of(list: Vec<Value>, project: &str) -> Vec<Value> {
    list.into_iter()
        .filter(|s| s["project"].as_str() == Some(project))
        .collect()
}

// ----------------------------------------------------------- workflows

fn workflows(
    ui: &mut Ui,
    p: &Session,
    data: &TabData,
    progress: Option<(&str, &crate::work_ui::Progress)>,
    pending: &mut Vec<Edit>,
) {
    intro(
        ui,
        Tab::Workflows,
        "Each workflow on this project with its steps and how many slides are through each. Your own tasks are in Work.",
    );
    let server = match &p.server_url {
        Some(u) => u.clone(),
        None if p.in_library => "local".to_owned(),
        None => {
            ui.label("Workflows run on library projects and server projects.");
            ui.weak("This project is a file opened on its own; add it to the slide library to run workflows on it.");
            return;
        }
    };
    match progress {
        Some((s, prog)) if s == server && p.id == prog.project => {
            crate::work_ui::progress_body(ui, &server, prog, pending);
        }
        _ => match &data.workflows_error {
            Some(e) => {
                ui.colored_label(crate::theme::tokens::ERROR, e);
            }
            None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.weak("Loading workflows");
                });
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_dataset_says_of_a_slide_is_no_result() {
        assert!(!is_result_source("catalog:camelyon16"));
        assert!(is_result_source("method:lab.x"));
    }

    #[test]
    fn a_copied_table_keeps_whole_numbers_and_its_shape() {
        let slide = |id: &str, pairs: &[(&str, &str)]| -> Slide {
            let pairs = pairs
                .iter()
                .map(|(k, v)| json!({ "key": k, "value": v, "source": "method:lab.x" }));
            let pairs: Vec<_> = pairs.collect();
            let s =
                json!({ "id": id, "name": format!("Slide\t{id}"), "uri": "/a", "metadata": pairs });
            serde_json::from_value(s).unwrap()
        };
        let all = [
            slide("1", &[("Share", "12.345678"), ("Note", "two\nlines")]),
            slide("2", &[("Share", "3")]),
        ];
        let text = as_text(&all.iter().collect::<Vec<_>>(), &result_columns(&all));
        assert_eq!(
            text,
            "Slide\tSlide id\tShare (method:lab.x)\tNote (method:lab.x)\n\
             Slide 1\t1\t12.345678\ttwo lines\n\
             Slide 2\t2\t3\t"
        );
    }
}
