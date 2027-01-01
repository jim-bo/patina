//! A project's patients: the Summary tab with a chart for each shared field
//! and how long patients lived, the Patients tab, and a page for each
//! patient. One filter goes across them and the Slides tab. In the slide
//! library they show the patients of all its projects.
//!
//! The numbers are worked out by [`patina_core::clinical_stats`], as they
//! are for the browser and for agents (`clinical.summary`).

use std::collections::HashSet;

use egui::{Align, Align2, Color32, FontId, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use patina_api::json;
use patina_core::Action;
use patina_core::clinical::{Patient, Place, Table, Value, case_of};
use patina_core::clinical_stats::{
    self, Ask, Chart, Count, Curve, GROUP, Point, STUDY, Summary, Survival, Who,
};
use patina_core::measured::{self, Measurement, Numbers};
use patina_core::project::{Scope, Slide, SlideFilter, SlideId};
use patina_core::scans::ScanSet;

use crate::annotate::Edit;
use crate::loader::block_on;
use crate::project::Session;
use crate::theme::tokens;

/// Patients who fit, everyone, and what a filter on the same field leaves
/// out.
const FIT: Color32 = Color32::from_rgb(0x00, 0xa8, 0x88);
const ALL: Color32 = Color32::from_rgb(0x59, 0x60, 0x6b);
const OFF: Color32 = Color32::from_rgb(0x85, 0x8d, 0x99);
const REST: Color32 = Color32::from_rgb(0xa8, 0xad, 0xb5);
/// Curves. Purple is an AI's (rule AI-1 in docs/design.md), so it is not
/// here.
const HUES: [Color32; 5] = [
    Color32::from_rgb(0x33, 0x8c, 0xed),
    Color32::from_rgb(0xe7, 0x66, 0x24),
    FIT,
    Color32::from_rgb(0xd2, 0x8e, 0x05),
    Color32::from_rgb(0xd5, 0x51, 0x81),
];
const TIME: &str = "survival-days";
/// The narrowest card, and the space between two.
const CARD: f32 = 280.0;
const GAP: f32 = 12.0;
const ROW: f32 = 26.0;
/// A curve's place in the legend.
const KEY: egui::Vec2 = vec2(190.0, 48.0);

struct Data {
    patients: Vec<Patient>,
    /// In the library, each with the project it is in.
    tables: Vec<(Option<Place>, Table)>,
    scans: Vec<ScanSet>,
    /// The slides and scans, by project likewise.
    images: Vec<(Option<Place>, Vec<Slide>)>,
    /// What Patina measured on the scans and slides.
    numbers: Vec<Numbers>,
}

/// A patient's study, name and project ([`which`]).
type Which = (String, String, String);

/// What the patient tabs show, and of whom.
#[derive(Default)]
pub struct PatientsUi {
    pub who: Who,
    ask: Ask,
    sort: String,
    down: bool,
    /// The patient whose page is open.
    open: Option<Which>,
    /// `None`: to be read, or read again.
    data: Option<Result<Data, String>>,
    /// What `sum`, `list` and `fit` answer.
    asked: Option<(Who, Ask, String, bool)>,
    sum: Option<Summary>,
    list: Vec<Patient>,
    fit: HashSet<SlideId>,
    /// The table whose measured numbers are offered.
    offered: usize,
}

impl PatientsUi {
    /// The project changed: read its patients again when they are next
    /// needed.
    pub fn stale(&mut self) {
        self.data = None;
    }

    /// What `clinical.export` needs to save what the Patients tab lists.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn listed(&self) -> patina_api::Value {
        json!({
            "filters": self.who.filters,
            "text": self.who.text,
            "sort": self.sort,
            "down": self.down,
            "measured": self.ask.measures.measured,
            "checked": self.ask.measures.checked,
        })
    }

    /// Whether the filter leaves a slide in the Slides tab.
    pub fn shows(&self, slide: &str) -> bool {
        self.who.everyone() || self.asked.is_none() || self.fit.contains(slide)
    }
}

fn read(p: &Session) -> Result<Data, String> {
    let get = async {
        if p.library_view {
            let (patients, places) = p.store.patients_across().await?;
            let (mut tables, mut scans, mut images) = (Vec::new(), Vec::new(), Vec::new());
            for at in places {
                let id = at.id.as_str().into();
                scans.extend(p.store.list_scans(&id).await?);
                let its = p.store.tables_by_patient(&id).await?;
                tables.extend(its.into_iter().map(|t| (Some(at.clone()), t)));
                let its = p.store.images(&id).await?;
                images.push((Some(at.clone()), its));
            }
            return Ok(Data {
                patients,
                numbers: measured::numbers(tables.iter().map(|t| &t.1)),
                tables,
                scans,
                images,
            });
        }
        let tables = p.store.tables_by_patient(&p.id).await?;
        Ok(Data {
            patients: p.store.list_patients(&p.id).await?,
            numbers: measured::numbers(&tables),
            tables: tables.into_iter().map(|t| (None, t)).collect(),
            scans: p.store.list_scans(&p.id).await?,
            images: vec![(None, p.store.images(&p.id).await?)],
        })
    };
    block_on(get).map_err(|e: patina_core::PatinaError| e.to_string())
}

/// Read the patients and count them, if anything changed. `shown`: a patient
/// tab is in front.
pub fn ready(p: &mut Session, shown: bool) {
    if !shown && p.ui.patients.who.everyone() && p.ui.patients.asked.is_none() {
        return;
    }
    if p.ui.patients.data.is_none() {
        let data = read(p);
        p.ui.patients.data = Some(data);
        p.ui.patients.asked = None;
    }
    let u = &mut p.ui.patients;
    let Some(Ok(d)) = &u.data else {
        return;
    };
    let now = (u.who.clone(), u.ask.clone(), u.sort.clone(), u.down);
    if u.asked.as_ref() == Some(&now) {
        return;
    }
    let mut patients = d.patients.clone();
    measured::attach(
        &mut patients,
        d.tables.iter().map(|t| &t.1),
        &u.ask.measures,
        &u.who,
        &[&u.ask.by, &u.ask.x, &u.ask.y, &u.sort],
    );
    let mut sum = clinical_stats::summary(&patients, &u.who, &u.ask);
    sum.imageless = (d.images.iter())
        .filter_map(|(at, images)| {
            let its = d.tables.iter().filter(|(t, _)| t == at);
            let its: Vec<Table> = its.map(|(_, t)| t.clone()).collect();
            clinical_stats::imageless(&its, images, &u.who.text)
        })
        .reduce(clinical_stats::Imageless::and);
    plotted(&sum, &mut u.ask);
    u.sum = Some(sum);
    u.list = clinical_stats::find(patients, &u.who, &u.sort, u.down);
    u.fit = u
        .list
        .iter()
        .flat_map(|p| u.who.slides(p).into_iter().cloned())
        .collect();
    u.asked = Some(now);
    p.apply_query();
}

/// Two numbers to set against each other, where none are chosen or one is not
/// there any more.
fn plotted(sum: &Summary, ask: &mut Ask) {
    let all: Vec<&str> = numbers_of(sum).map(|c| c.field.as_str()).collect();
    if all.len() < 2 {
        return;
    }
    for i in 0..2 {
        let (one, other) = if i == 0 {
            (&ask.x, &ask.y)
        } else {
            (&ask.y, &ask.x)
        };
        if all.contains(&one.as_str()) {
            continue;
        }
        let new = all.iter().find(|f| *f != other).map(|f| (*f).to_owned());
        *(if i == 0 { &mut ask.x } else { &mut ask.y }) = new.unwrap_or_default();
    }
}

/// The charts of numbers, without the follow-up time: it ends for many
/// reasons, so as a number by itself it misleads.
fn numbers_of(sum: &Summary) -> impl Iterator<Item = &Chart> {
    let all = sum.charts.iter();
    all.filter(|c| !c.bins.is_empty() && c.field != TIME)
}

// ---- words ----

fn many(n: usize, one: &str) -> String {
    format!("{} {one}{}", grouped(n), if n == 1 { "" } else { "s" })
}

/// 12345 as 12,345.
fn grouped(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn num(n: f64) -> String {
    if n != 0.0 && n.abs() < 0.1 {
        return measured::short(n);
    }
    let k = if n.abs() < 10.0 { 100.0 } else { 10.0 };
    ((n * k).round() / k).to_string()
}

/// Beside an axis, where there is little room: 1.5M.
fn tick(n: f64) -> String {
    let (k, unit) = match n.abs() {
        a if a >= 1e9 => (1e9, "B"),
        a if a >= 1e6 => (1e6, "M"),
        a if a >= 1e5 => (1e3, "K"),
        _ => return num(n),
    };
    format!("{}{unit}", (n / k * 100.0).round() / 100.0)
}

/// What people call the lack of a value.
fn none(field: &str, checked: bool) -> &'static str {
    match (measured::is_measured(field), checked) {
        (false, _) => "Not stated",
        (true, false) => "Not measured",
        (true, true) => "Not measured, or not checked",
    }
}

fn range(from: f64, to: f64, unit: &str) -> String {
    let text = format!("{} to under {} {unit}", num(from), num(to));
    text.trim_end().to_owned()
}

fn images(slides: usize, scans: usize) -> String {
    let both = [(scans, "scan"), (slides, "slide")];
    let said: Vec<String> = both
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, what)| many(n, what))
        .collect();
    said.join(" and ")
}

/// A filter in words: "Stage group: Stage I, Stage II".
fn in_words(f: &clinical_stats::Filter, sum: &Summary, checked: bool) -> String {
    let chart = sum.charts.iter().find(|c| c.field == f.field);
    let label = |v: &String| {
        let bar = chart.and_then(|c| c.bars.iter().find(|b| b.value == *v));
        bar.map_or_else(|| v.clone(), |b| b.label.clone())
    };
    let mut parts: Vec<String> = f.any.iter().map(label).collect();
    if let (Some(a), Some(b)) = (f.from, f.to) {
        parts.push(range(a, b, chart.map_or("", |c| &c.unit)));
    }
    if f.missing {
        parts.push(none(&f.field, checked).to_lowercase());
    }
    let name = chart.map_or(f.field.as_str(), |c| &c.label);
    format!("{name}: {}", parts.join(", "))
}

// ---- the filter ----

/// Whom the project shows: how many patients, and each filter with a way to
/// drop it.
pub fn filter_line(ui: &mut Ui, u: &mut PatientsUi) {
    let Some(sum) = &u.sum else {
        return;
    };
    let mut drop = None;
    let mut clear = false;
    ui.horizontal_wrapped(|ui| {
        let Count { all, fit } = sum.patients;
        let everyone = u.who.everyone();
        let text = if everyone {
            many(all, "patient")
        } else {
            format!("{} of {}", grouped(fit), many(all, "patient"))
        };
        ui.label(RichText::new(text).size(15.0).strong());
        for f in &u.who.filters {
            let words = in_words(f, sum, u.ask.measures.checked);
            if ui
                .add(egui::Button::selectable(true, format!("{words}  ×")))
                .on_hover_text("Drop this filter")
                .accessible_name(format!("Drop the filter {words}"))
                .clicked()
            {
                drop = Some(f.field.clone());
            }
        }
        if !u.who.text.trim().is_empty() {
            ui.weak(format!("Name has “{}”", u.who.text.trim()));
        }
        if !everyone && ui.button("Show all patients").clicked() {
            clear = true;
        }
    });
    if let Some(f) = drop {
        u.who.drop_filter(&f);
    }
    if clear {
        u.who = Who::default();
    }
}

/// The images that say no patient, which nothing here counts, and a way to
/// them. Several projects each have their own.
fn left_out(ui: &mut Ui, p: &mut Session, pending: &mut Vec<Edit>) {
    if p.library_view {
        return;
    }
    let slides = p.slides.iter().filter(|s| case_of(s).is_none()).count();
    let Some(Ok(d)) = &p.ui.patients.data else {
        return;
    };
    let all = d.scans.iter().flat_map(|s| &s.scans);
    let scans: Vec<_> = all.filter(|s| s.case.trim().is_empty()).collect();
    if slides + scans.len() == 0 {
        return;
    }
    let mut show = false;
    ui.horizontal_wrapped(|ui| {
        ui.label(if slides + scans.len() == 1 {
            format!(
                "{} has no patient and is not counted here.",
                images(slides, scans.len())
            )
        } else {
            format!(
                "{} have no patient and are not counted here.",
                images(slides, scans.len())
            )
        });
        if slides > 0 {
            show = ui
                .button(if slides == 1 {
                    "Show the slide"
                } else {
                    "Show the slides"
                })
                .on_hover_text("A slide's patient is its Case, among its values in the Slides tab")
                .clicked();
        }
        if !scans.is_empty() {
            ui.menu_button("Open a scan", |ui| {
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        for s in scans {
                            let name = if s.name.is_empty() { &s.key } else { &s.name };
                            let text = format!("{} {name}", s.modality);
                            if ui.button(text.trim()).clicked() {
                                pending.push((
                                    "series.open",
                                    json!({ "source": s.key, "project": p.id.to_string() }),
                                ));
                                ui.close();
                            }
                        }
                    });
            });
        }
    });
    if show {
        // Neither filter may hide them.
        p.ui.patients.who = Who::default();
        p.query.filter = SlideFilter {
            scope: Scope::NoPatient,
            ..SlideFilter::default()
        };
        p.apply_query();
        pending.push(("go.projects", json!({ "tab": "slides" })));
    }
}

/// The patients of the tables that have no image, by name.
fn imageless(ui: &mut Ui, u: &PatientsUi) {
    if let Some(none) = u.sum.as_ref().and_then(|s| s.imageless.as_ref()) {
        ui.label(none.said(!u.who.text.trim().is_empty()));
    }
}

/// The tables counted from cells that have changed since, and a way to count
/// those again.
fn old_counts(ui: &mut Ui, p: &mut Session) {
    let Some(Ok(d)) = &p.ui.patients.data else {
        return;
    };
    let mut again = None;
    for (at, t) in &d.tables {
        let counted = t.measured.as_ref().and_then(|m| m.counted.as_ref());
        let Some(c) = counted.filter(|c| !c.changed.is_empty()) else {
            continue;
        };
        ui.horizontal_wrapped(|ui| {
            let n = c.changed.len();
            ui.colored_label(
                crate::theme::tokens::WARNING,
                format!(
                    "{}: the cells on {} have changed since they were counted.",
                    t.name,
                    many(n, "slide")
                ),
            );
            // In the library it isn't the open project's.
            #[cfg(not(target_arch = "wasm32"))]
            if at.is_none() && ui.button("Count again…").clicked() {
                again = patina_core::slide_cells::What::again(c);
            }
            #[cfg(target_arch = "wasm32")]
            let _ = at;
        });
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some((what, slides)) = again {
        p.ui.cell_count = Some(crate::slide_cells_ui::CellCount::again(what, slides));
    }
    #[cfg(target_arch = "wasm32")]
    let _: Option<()> = again;
}

// ---- measured numbers ----

/// Which of the numbers that Patina measured are shown beside the patients'
/// own. There can be thousands, so each is chosen.
fn measured_line(ui: &mut Ui, u: &mut PatientsUi) {
    let Some(Ok(d)) = u.data.as_ref().filter(|d| match d {
        Ok(d) => !d.numbers.is_empty(),
        Err(_) => false,
    }) else {
        return;
    };
    u.offered = u.offered.min(d.numbers.len() - 1);
    let (mut add, mut drop) = (None, None);
    let shown = u.ask.measures.measured.clone();
    ui.horizontal_wrapped(|ui| {
        ui.weak("Measured");
        if d.numbers.len() > 1 {
            egui::ComboBox::from_id_salt("measured-table")
                .selected_text(&d.numbers[u.offered].name)
                .width(170.0)
                .show_ui(ui, |ui| {
                    for (i, t) in d.numbers.iter().enumerate() {
                        ui.selectable_value(&mut u.offered, i, &t.name);
                    }
                })
                .response
                .accessible_name("Measured on");
        } else {
            ui.strong(&d.numbers[0].name);
        }
        egui::ComboBox::from_id_salt("measured-number")
            .selected_text("Add a measurement…")
            .width(170.0)
            .show_ui(ui, |ui| {
                let all = &d.numbers[u.offered].numbers;
                for n in all.iter().filter(|n| !shown.contains(&n.field)) {
                    let text = match n.unit.as_str() {
                        "" => n.label.clone(),
                        unit => format!("{}, {unit}", n.label),
                    };
                    if ui.selectable_label(false, text).clicked() {
                        add = Some(n.field.clone());
                    }
                }
            })
            .response
            .accessible_name("Add a measurement");
        for field in &shown {
            let mut all = d.numbers.iter();
            let name = all.find_map(|t| {
                let n = t.numbers.iter().find(|n| n.field == *field)?;
                Some(format!("{}, {}", n.label, t.name))
            });
            let name = name.unwrap_or_else(|| field.clone());
            if ui
                .button(format!("{name}  ×"))
                .on_hover_text("Stop showing it")
                .accessible_name(format!("Stop showing {name}"))
                .clicked()
            {
                drop = Some(field.clone());
            }
        }
        if !shown.is_empty() {
            ui.checkbox(&mut u.ask.measures.checked, "Only what a person checked");
        }
    });
    if let Some(f) = add {
        // Set against the number across, so that it is seen with another.
        if u.ask.x != f {
            u.ask.y.clone_from(&f);
        }
        u.ask.measures.measured.push(f);
    }
    if let Some(f) = drop {
        u.ask.measures.measured.retain(|m| *m != f);
        u.who.drop_filter(&f);
        for of in [&mut u.ask.by, &mut u.ask.x, &mut u.ask.y, &mut u.sort] {
            if *of == f {
                of.clear();
            }
        }
    }
}

// ---- adding data ----

fn add_buttons(ui: &mut Ui, p: &Session, pending: &mut Vec<Edit>) {
    let why = p.check(Action::Organise).err();
    let mut button = |ui: &mut Ui, text: &str, command: &'static str| {
        let b = ui.add_enabled(why.is_none(), egui::Button::new(text));
        if b.on_disabled_hover_text(why.as_deref().unwrap_or_default())
            .clicked()
        {
            pending.push((command, json!({})));
        }
    };
    if !cfg!(target_arch = "wasm32") {
        button(ui, "Import patient data…", "clinical.import");
        if !patina_core::clinical_import::published_for(&p.slides).is_empty() {
            button(ui, "Add published patient data…", "clinical.add-published");
        }
        button(ui, "Count cells on slides…", "clinical.count-cells");
    } else {
        ui.weak("Patient data is added in the desktop app.");
    }
}

/// `false` when there is nothing to show but what is said here.
fn has_data(ui: &mut Ui, p: &mut Session, pending: &mut Vec<Edit>) -> bool {
    let mut again = false;
    match &p.ui.patients.data {
        Some(Ok(d)) if !d.tables.is_empty() => return true,
        Some(Err(e)) => {
            ui.colored_label(tokens::ERROR, e);
            again = ui.button("Try again").clicked();
        }
        _ if p.library_view => {
            ui.heading("No patient data yet");
            ui.label("Patient data belongs to a project. Open one and add it on its Summary tab; the patients of all projects then show here together.");
        }
        _ => {
            ui.heading("No patient data yet");
            ui.label("This project knows which images it has, and nothing else about its patients. With a table of their age, stage or follow-up you can count them, compare survival, and go from any number to the images.");
            ui.add_space(8.0);
            ui.horizontal(|ui| add_buttons(ui, p, pending));
        }
    }
    if again {
        p.ui.patients.stale();
    }
    false
}

/// The tables the values come from.
fn sources(ui: &mut Ui, p: &Session, d: &Data, pending: &mut Vec<Edit>) {
    let why = p.check(Action::Organise).err();
    egui::CollapsingHeader::new(format!(
        "Where the values come from ({})",
        many(d.tables.len(), "table")
    ))
    .id_salt("patient-tables")
    .show(ui, |ui| {
        for (at, t) in &d.tables {
            ui.horizontal_wrapped(|ui| {
                ui.strong(&t.name);
                ui.weak(many(t.rows.len(), "row"));
                origin(ui, &t.origin);
                if let Some(at) = at {
                    ui.weak(format!("In {}", at.name));
                    return;
                }
                if ui
                    .add_enabled(why.is_none(), egui::Button::new("Remove").small())
                    .on_hover_text("The slides stay. You can undo this.")
                    .on_disabled_hover_text(why.as_deref().unwrap_or_default())
                    .accessible_name(format!("Remove {}", t.name))
                    .clicked()
                {
                    pending.push(("clinical.remove", json!({ "table": t.id })));
                }
            });
        }
        if !p.library_view {
            ui.add_space(6.0);
            ui.horizontal(|ui| add_buttons(ui, p, pending));
        }
    });
}

fn origin(ui: &mut Ui, o: &patina_core::clinical::Origin) {
    ui.weak(if o.licence.is_empty() {
        "Licence not stated"
    } else {
        &o.licence
    });
    if o.page.starts_with("https://") || o.page.starts_with("http://") {
        ui.hyperlink_to("Source", &o.page);
    }
    if !o.citation.is_empty() {
        ui.weak(format!("Cite: {}", o.citation));
    }
}

/// In the library: whose patients these are.
fn across(ui: &mut Ui, p: &Session) {
    let Some(Ok(d)) = p.ui.patients.data.as_ref().filter(|_| p.library_view) else {
        return;
    };
    let mut projects: Vec<&str> = d.tables.iter().flat_map(|t| &t.0).map(|p| &*p.id).collect();
    projects.dedup();
    ui.weak(format!(
        "The patients of {} with patient data. A patient in several of them is counted once, if they come from the same public study or have a slide in both.",
        many(projects.len(), "project")
    ));
    ui.add_space(4.0);
}

/// Patients with the same name, who count apart.
fn namesakes(ui: &mut Ui, u: &PatientsUi) {
    let said = u.sum.as_ref().map(|s| s.namesakes.as_slice());
    if let Some(said) = said.and_then(clinical_stats::namesakes_said) {
        ui.colored_label(crate::theme::tokens::WARNING, said);
    }
}

// ---- Summary ----

pub fn summary(ui: &mut Ui, p: &mut Session, pending: &mut Vec<Edit>) {
    if !has_data(ui, p, pending) {
        return;
    }
    across(ui, p);
    filter_line(ui, &mut p.ui.patients);
    left_out(ui, p, pending);
    imageless(ui, &p.ui.patients);
    old_counts(ui, p);
    measured_line(ui, &mut p.ui.patients);
    namesakes(ui, &p.ui.patients);
    ui.add_space(8.0);
    let u = &mut p.ui.patients;
    let Some(sum) = &u.sum else {
        return;
    };
    let (who, ask, open) = (&mut u.who, &mut u.ask, &mut u.open);
    cards(ui, sum, |ui, card| match card {
        Card::Field(c) => field(ui, c, who, ask.measures.checked),
        Card::Survival(s) => survival(ui, s, sum, who, ask),
        Card::Plot => {
            if let Some(one) = scatter(ui, sum, who, ask) {
                *open = Some(one);
                pending.push(("go.projects", json!({ "tab": "patients" })));
            }
        }
    });
    ui.weak(format!(
        "Grey is all {}; green is the patients you are looking at, with {}. Click a bar to filter by it. Values come from the project's tables and were matched to shared fields by a program or a person; no pathologist or radiologist has checked the matching.{}",
        many(sum.patients.all, "patient"),
        match images(sum.slides.fit, sum.scans.fit) {
            s if s.is_empty() => "no images".to_owned(),
            s => s,
        },
        if ask.measures.measured.is_empty() {
            ""
        } else {
            " Measured numbers are for research, not for care."
        },
    ));
    ui.add_space(8.0);
    if let Some(Ok(d)) = &p.ui.patients.data {
        sources(ui, p, d, pending);
    }
}

enum Card<'a> {
    Field(&'a Chart),
    Survival(&'a Survival),
    /// Two numbers of each patient against each other.
    Plot,
}

/// Lay the cards out in columns, each where there is room first. A plot of
/// time takes two columns.
fn cards(ui: &mut Ui, sum: &Summary, mut draw: impl FnMut(&mut Ui, Card<'_>)) {
    // Clear of the scroll bar.
    let width = ui.available_width() - 8.0;
    let n = (((width + GAP) / (CARD + GAP)).floor() as usize).clamp(1, 4);
    let one = (width - GAP * (n - 1) as f32) / n as f32;
    let mut all: Vec<Card> = sum
        .charts
        .iter()
        .filter(|c| c.field != TIME)
        .map(Card::Field)
        .collect();
    if let Some(s) = &sum.survival {
        all.insert(n.min(all.len()), Card::Survival(s));
    }
    if numbers_of(sum).count() > 1 {
        all.insert((n + 1).min(all.len()), Card::Plot);
    }
    let origin = ui.cursor().min;
    let mut bottom = vec![0.0f32; n];
    for card in all {
        let span = match card {
            Card::Survival(_) | Card::Plot => n.min(2),
            _ => 1,
        };
        let top = |i: usize| bottom[i..i + span].iter().copied().fold(0.0, f32::max);
        let at = (0..=n - span)
            .min_by(|a, b| top(*a).total_cmp(&top(*b)))
            .unwrap_or(0);
        let y = top(at);
        let min = origin + vec2(at as f32 * (one + GAP), y);
        let w = one * span as f32 + GAP * (span - 1) as f32;
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .id_salt((at, y as i32))
                .max_rect(Rect::from_min_size(min, vec2(w, f32::INFINITY)))
                .layout(egui::Layout::top_down(Align::Min)),
        );
        let drawn = egui::Frame::new()
            .fill(tokens::BG_RAISED)
            .stroke(Stroke::new(1.0, tokens::BORDER))
            .corner_radius(tokens::RADIUS_CARD)
            .inner_margin(12.0)
            .show(&mut child, |ui| {
                ui.set_width(w - 26.0);
                draw(ui, card);
            });
        let end = y + drawn.response.rect.height() + GAP;
        bottom[at..at + span].fill(end);
    }
    ui.allocate_space(vec2(width, bottom.into_iter().fold(0.0, f32::max)));
}

fn title(ui: &mut Ui, text: &str) -> egui::Response {
    ui.label(RichText::new(text).size(14.5).strong())
}

fn counted(c: Count, everyone: bool) -> String {
    if everyone {
        many(c.all, "patient")
    } else {
        format!("{} of {}", grouped(c.fit), many(c.all, "patient"))
    }
}

/// How many patients have each value of one field.
fn field(ui: &mut Ui, c: &Chart, who: &mut Who, checked: bool) {
    title(ui, &c.label).on_hover_text(&c.about);
    let on = who.on(&c.field).cloned();
    let everyone = who.everyone();
    let without = on.as_ref().is_some_and(|f| f.missing);
    if c.bins.is_empty() {
        let bars = c.bars.iter().map(|b| b.count.all);
        let most = bars.chain([c.missing.all]).max().unwrap_or(1).max(1);
        for b in &c.bars {
            let picked = on.as_ref().is_some_and(|f| f.any.contains(&b.value));
            if bar(
                ui,
                &b.label,
                b.count,
                most,
                (on.is_none() || picked, picked),
                everyone,
            ) {
                who.toggle(&c.field, &b.value);
            }
        }
        if c.missing.all > 0
            && bar(
                ui,
                "Not stated",
                c.missing,
                most,
                (on.is_none() || without, without),
                everyone,
            )
        {
            who.toggle_missing(&c.field);
        }
        if c.more > 0 {
            ui.weak(format!("And {}", many(c.more, "rarer value")));
        }
    } else {
        histogram(ui, c, who, on.as_ref(), everyone);
        if c.missing.all > 0
            && ui
                .add(egui::Button::selectable(
                    without,
                    format!(
                        "{}: {}",
                        none(&c.field, checked),
                        counted(c.missing, everyone)
                    ),
                ))
                .clicked()
        {
            who.toggle_missing(&c.field);
        }
    }
    if !c.note.is_empty() {
        ui.weak(&c.note);
    }
    if !c.details.is_empty() {
        ui.weak(format!(
            "Stated in different ways: {}",
            c.details.join(", ")
        ))
        .on_hover_text("These may not be comparable with each other");
    }
}

/// One value: its name, a bar, and how many. `(on, picked)`: whether the
/// filter leaves it in, and whether it is chosen itself.
fn bar(
    ui: &mut Ui,
    label: &str,
    c: Count,
    most: usize,
    (on, picked): (bool, bool),
    everyone: bool,
) -> bool {
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    let said = format!("{label}: {}", counted(c, everyone));
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, picked, &said));
    let painter = ui.painter_at(rect);
    let row = rect.shrink2(vec2(0.0, 1.0));
    if picked {
        painter.rect_filled(row, 5.0, tokens::ACCENT_BG);
    } else if r.hovered() || r.has_focus() {
        painter.rect_filled(row, 5.0, tokens::CONTROL);
    }
    let ink = if on { tokens::TEXT } else { tokens::TEXT_WEAK };
    let font = FontId::proportional(13.0);
    let name = row.shrink2(vec2(6.0, 0.0));
    let left = rect.left() + rect.width() * 0.42;
    let right = rect.right() - 46.0;
    let galley = {
        let mut job = egui::text::LayoutJob::simple_singleline(label.to_owned(), font.clone(), ink);
        job.wrap = egui::text::TextWrapping::truncate_at_width(left - name.left() - 6.0);
        ui.fonts_mut(|f| f.layout_job(job))
    };
    painter.galley(
        pos2(name.left(), row.center().y - galley.size().y / 2.0),
        galley,
        ink,
    );
    let part = |n: usize| {
        let x = left + (right - left) * n as f32 / most as f32;
        Rect::from_min_max(
            pos2(left, row.center().y - 5.5),
            pos2(x, row.center().y + 5.5),
        )
    };
    painter.rect_filled(part(c.all), 2.0, ALL);
    painter.rect_filled(part(c.fit), 2.0, if on { FIT } else { OFF });
    painter.text(
        pos2(row.right() - 6.0, row.center().y),
        Align2::RIGHT_CENTER,
        grouped(c.fit),
        font,
        ink,
    );
    r.on_hover_text(said).clicked()
}

fn histogram(
    ui: &mut Ui,
    c: &Chart,
    who: &mut Who,
    on: Option<&clinical_stats::Filter>,
    everyone: bool,
) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 128.0), Sense::hover());
    let plot = Rect::from_min_max(rect.min, pos2(rect.right(), rect.bottom() - 18.0));
    let most = c.bins.iter().map(|b| b.count.all).max().unwrap_or(1).max(1) as f32;
    let one = plot.width() / c.bins.len() as f32;
    let every = c.bins.len().div_ceil(5);
    let small = FontId::proportional(11.5);
    let ranged = on.and_then(|f| f.from.zip(f.to));
    for (i, b) in c.bins.iter().enumerate() {
        let x = plot.left() + one * i as f32;
        let cell = Rect::from_min_max(pos2(x, plot.top()), pos2(x + one, plot.bottom()));
        let r = ui.interact(cell, ui.scope_id().with((&c.field, i)), Sense::click());
        let picked = ranged.is_some_and(|(from, to)| b.from >= from && b.to <= to);
        let said = format!(
            "{}: {}",
            range(b.from, b.to, &c.unit),
            counted(b.count, everyone)
        );
        r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, picked, &said));
        let painter = ui.painter();
        if r.hovered() || r.has_focus() {
            painter.rect_filled(cell, 3.0, tokens::CONTROL);
        }
        let part = |n: usize| {
            let top = plot.bottom() - plot.height() * n as f32 / most;
            Rect::from_min_max(pos2(x + 1.0, top), pos2(x + one - 1.0, plot.bottom()))
        };
        painter.rect_filled(part(b.count.all), 2.0, ALL);
        painter.rect_filled(
            part(b.count.fit),
            2.0,
            if on.is_none() || picked { FIT } else { OFF },
        );
        if i % every == 0 {
            painter.text(
                pos2(x, plot.bottom() + 3.0),
                Align2::LEFT_TOP,
                tick(b.from),
                small.clone(),
                tokens::TEXT_WEAK,
            );
        }
        if r.on_hover_text(said).clicked() {
            who.toggle_bin(&c.field, b.from, b.to);
        }
    }
    ui.painter().hline(
        plot.x_range(),
        plot.bottom(),
        Stroke::new(1.0, tokens::BORDER),
    );
    if !c.unit.is_empty() {
        ui.weak(&c.unit);
    }
}

// ---- two numbers ----

/// Round numbers that cover `values`: about five steps.
fn axis(values: impl Iterator<Item = f64> + Clone) -> Vec<f64> {
    let low = values.clone().fold(f64::INFINITY, f64::min);
    let high = values.fold(f64::NEG_INFINITY, f64::max);
    let rough = ((high - low) / 5.0).max(1e-9).max(low.abs() * 1e-6);
    let ten = 10f64.powf(rough.log10().floor());
    let step = [1.0, 2.0, 5.0, 10.0].map(|k| k * ten);
    let step = step.into_iter().find(|s| *s >= rough).unwrap_or(ten * 10.0);
    let first = (low / step).floor();
    let last = (high / step).ceil().max(first + 1.0);
    (0..=(last - first) as usize)
        .map(|i| (first + i as f64) * step)
        .collect()
}

/// Two numbers of each patient against each other. A click on a dot gives
/// its patient, to open.
fn scatter(ui: &mut Ui, sum: &Summary, who: &Who, ask: &mut Ask) -> Option<Which> {
    let all: Vec<&Chart> = numbers_of(sum).collect();
    let named = |c: &Chart| match c.unit.as_str() {
        "" => c.label.clone(),
        unit => format!("{}, {unit}", c.label),
    };
    ui.horizontal_wrapped(|ui| {
        title(ui, "Patient by patient");
        for (what, field) in [("Up", &mut ask.y), ("Across", &mut ask.x)] {
            ui.add_space(8.0);
            ui.weak(what);
            let now = all.iter().find(|c| c.field == *field);
            egui::ComboBox::from_id_salt(what)
                .selected_text(now.map_or("", |c| &c.label))
                .width(140.0)
                .show_ui(ui, |ui| {
                    for c in &all {
                        ui.selectable_value(field, c.field.clone(), &c.label);
                    }
                })
                .response
                .accessible_name(what);
        }
    });
    let find = |id: &str| all.iter().find(|c| c.field == id);
    let (Some(up), Some(across)) = (find(&ask.y), find(&ask.x)) else {
        return None;
    };
    if sum.points.is_empty() {
        ui.weak("No patient has both.");
        return None;
    }
    ui.weak(named(up));
    let people = |all: &mut dyn Iterator<Item = &Point>| {
        let ids: HashSet<Which> = all.map(whose).collect();
        ids.len()
    };
    let n = people(&mut sum.points.iter());
    let fit = people(&mut sum.points.iter().filter(|p| p.fit));
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 250.0), Sense::hover());
    let r = ui.interact(rect, ui.scope_id().with("dots"), Sense::click());
    r.widget_info(|| {
        let text = format!(
            "{} against {}, {}",
            named(up),
            named(across),
            many(n, "patient")
        );
        egui::WidgetInfo::labeled(egui::Role::Image, true, text)
    });
    let (xs, ys) = (
        axis(sum.points.iter().map(|p| p.x)),
        axis(sum.points.iter().map(|p| p.y)),
    );
    let plot = Rect::from_min_max(rect.min + vec2(48.0, 8.0), rect.max - vec2(14.0, 20.0));
    let part = |all: &[f64], v: f64| ((v - all[0]) / (all[all.len() - 1] - all[0])) as f32;
    let at = |x: f64, y: f64| {
        pos2(
            plot.left() + plot.width() * part(&xs, x),
            plot.bottom() - plot.height() * part(&ys, y),
        )
    };
    let painter = ui.painter();
    let small = FontId::proportional(11.5);
    for y in &ys {
        let to = at(xs[0], *y);
        painter.hline(plot.x_range(), to.y, Stroke::new(1.0, tokens::BORDER));
        painter.text(
            to - vec2(6.0, 0.0),
            Align2::RIGHT_CENTER,
            tick(*y),
            small.clone(),
            tokens::TEXT_WEAK,
        );
    }
    for x in &xs {
        painter.text(
            at(*x, ys[0]) + vec2(0.0, 4.0),
            Align2::CENTER_TOP,
            tick(*x),
            small.clone(),
            tokens::TEXT_WEAK,
        );
    }
    let near = r.hover_pos().and_then(|to| {
        let far = |p: &&Point| at(p.x, p.y).distance(to);
        let near = sum.points.iter().min_by(|a, b| far(a).total_cmp(&far(b)))?;
        (far(&near) < 12.0).then_some(near)
    });
    // Those who fit lie on top.
    for fits in [false, true] {
        for p in sum.points.iter().filter(|p| p.fit == fits) {
            let (size, colour) = if fits { (4.0, FIT) } else { (3.0, ALL) };
            painter.circle(
                at(p.x, p.y),
                size,
                colour,
                Stroke::new(1.0, tokens::BG_RAISED),
            );
        }
    }
    if let Some(p) = near {
        painter.circle_stroke(at(p.x, p.y), 6.0, Stroke::new(1.5, tokens::TEXT));
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    ui.weak(match near {
        Some(p) => format!(
            "{}: {} {} against {} {}",
            p.id,
            num(p.y),
            up.unit,
            num(p.x),
            across.unit
        ),
        None => named(across),
    });
    let mut said = if who.everyone() {
        format!("{} with both.", many(n, "patient"))
    } else {
        format!(
            "{} of {} with both are in green.",
            grouped(fit),
            many(n, "patient")
        )
    };
    if sum.points.len() > n {
        said += &format!(
            " There are {} dots, one for each scan or slide.",
            sum.points.len()
        );
    }
    said += " Click a dot to open its patient; the Patients tab lists the same numbers.";
    ui.weak(said);
    near.filter(|_| r.clicked()).map(whose)
}

fn whose(p: &Point) -> Which {
    (p.study.clone(), p.id.clone(), p.project.clone())
}

// ---- survival ----

/// The share alive on a day, or `None` when nobody was followed so long.
fn alive(c: &Curve, day: f64) -> Option<f64> {
    if c.steps.last().is_none_or(|s| day > s.0) {
        return None;
    }
    c.steps.iter().rfind(|s| s.0 <= day).map(|s| s.1)
}

fn followed(c: &Curve, day: f64) -> usize {
    let past = |all: &[f64]| all.iter().filter(|d| **d >= day).count();
    past(&c.died) + past(&c.censored)
}

/// A value keeps its colour while the filter changes who is counted.
fn colours(s: &Survival, sum: &Summary) -> Vec<Color32> {
    if s.by.is_empty() {
        return vec![FIT];
    }
    if s.by == GROUP {
        let of = |c: &Curve| {
            if c.label == "Everyone else" {
                REST
            } else {
                FIT
            }
        };
        return s.curves.iter().map(of).collect();
    }
    let chart = sum.charts.iter().find(|c| c.field == s.by);
    let own: Option<Vec<usize>> = s
        .curves
        .iter()
        .map(|c| {
            let at = chart?.bars.iter().position(|b| b.value == c.value)?;
            (at < HUES.len()).then_some(at)
        })
        .collect();
    let own = own.unwrap_or_else(|| (0..s.curves.len()).collect());
    own.into_iter().map(|i| HUES[i % HUES.len()]).collect()
}

fn survival(ui: &mut Ui, s: &Survival, sum: &Summary, who: &Who, ask: &mut Ask) {
    ui.horizontal_wrapped(|ui| {
        title(ui, "Overall survival");
        ui.add_space(12.0);
        ui.weak("Compare by");
        let group = "These patients and everyone else";
        let now = match s.by.as_str() {
            "" => "Nothing, all together",
            GROUP => group,
            by => s.choices.iter().find(|c| c.0 == by).map_or(by, |c| &c.1),
        };
        egui::ComboBox::from_id_salt("survival-by")
            .selected_text(now)
            .width(180.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut ask.by, String::new(), "Nothing, all together");
                ui.add_enabled_ui(!who.everyone() || ask.by == GROUP, |ui| {
                    ui.selectable_value(&mut ask.by, GROUP.into(), group)
                        .on_disabled_hover_text("Choose some patients first");
                });
                for (id, label) in &s.choices {
                    ui.selectable_value(&mut ask.by, id.clone(), label);
                }
            })
            .response
            .accessible_name("Compare by");
    });
    if s.curves.is_empty() {
        ui.weak("None of these patients has both a follow-up time and a vital status.");
        return;
    }
    let colour = colours(s, sum);
    let legend = ui.cursor();
    // The legend says how many are alive where the pointer is, so it is
    // drawn once the pointer's day is known.
    let across = (legend.width() / KEY.x).max(1.0) as usize;
    let height = KEY.y * s.curves.len().div_ceil(across) as f32;
    ui.add_space(height);
    let last = s
        .curves
        .iter()
        .filter_map(|c| c.steps.last())
        .map(|s| s.0)
        .fold(1.0, f64::max);
    let (days, one, name) = if last > 3.0 * 365.25 {
        (365.25, "year", "years")
    } else {
        (30.4375, "month", "months")
    };
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 220.0), Sense::hover());
    let ends: Vec<String> = s
        .curves
        .iter()
        .map(|c| {
            format!(
                "{}, {:.0}% alive at the end",
                c.label,
                100.0 * c.steps[c.steps.len() - 1].1
            )
        })
        .collect();
    r.widget_info(|| {
        let text = format!(
            "Share of patients alive over {:.1} {name}: {}",
            last / days,
            ends.join("; ")
        );
        egui::WidgetInfo::labeled(egui::Role::Image, true, text)
    });
    let plot = Rect::from_min_max(rect.min + vec2(40.0, 6.0), rect.max - vec2(10.0, 22.0));
    let x = |day: f64| plot.left() + plot.width() * (day / last) as f32;
    let y = |share: f64| plot.bottom() - plot.height() * share as f32;
    let painter = ui.painter();
    let small = FontId::proportional(11.5);
    for q in 0..=4 {
        let share = f64::from(q) / 4.0;
        painter.hline(plot.x_range(), y(share), Stroke::new(1.0, tokens::BORDER));
        painter.text(
            pos2(plot.left() - 6.0, y(share)),
            Align2::RIGHT_CENTER,
            format!("{}%", q * 25),
            small.clone(),
            tokens::TEXT_WEAK,
        );
    }
    let room = if plot.width() < 380.0 { 5.0 } else { 8.0 };
    let step = [1.0, 2.0, 3.0, 5.0, 6.0, 10.0, 12.0, 20.0]
        .into_iter()
        .find(|k| last / days / k <= room)
        .unwrap_or(30.0);
    let ticks: Vec<f64> = (0..=(last / days / step).floor() as usize)
        .map(|i| i as f64 * step)
        .collect();
    for t in &ticks {
        painter.text(
            pos2(x(t * days), plot.bottom() + 4.0),
            Align2::CENTER_TOP,
            num(*t),
            small.clone(),
            tokens::TEXT_WEAK,
        );
    }
    let mut ticked = false;
    for (c, colour) in s.curves.iter().zip(&colour) {
        let line = Stroke::new(1.8, *colour);
        let mut points = Vec::new();
        let mut share = 1.0;
        for (day, to) in &c.steps {
            points.push(pos2(x(*day), y(share)));
            points.push(pos2(x(*day), y(*to)));
            share = *to;
        }
        painter.line(points, line);
        // Where someone was followed no further, unless it hides the line.
        if c.censored.len() <= 150 {
            for day in &c.censored {
                let at = y(alive(c, *day).unwrap_or(share));
                painter.vline(x(*day), at - 4.0..=at + 4.0, Stroke::new(1.2, *colour));
                ticked = true;
            }
        }
    }
    let when = r
        .hover_pos()
        .map(|p| (f64::from((p.x - plot.left()) / plot.width()) * last).clamp(0.0, last));
    if let Some(day) = when {
        painter.vline(x(day), plot.y_range(), Stroke::new(1.0, tokens::TEXT_WEAK));
    }
    for (i, (c, colour)) in s.curves.iter().zip(&colour).enumerate() {
        let at = legend.min + KEY * vec2((i % across) as f32, (i / across) as f32);
        let mut ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("curve", i))
                .max_rect(Rect::from_min_size(at, KEY - vec2(8.0, 0.0))),
        );
        ui.spacing_mut().item_spacing.y = 1.0;
        ui.horizontal(|ui| {
            let (dash, _) = ui.allocate_exact_size(vec2(14.0, 3.0), Sense::hover());
            ui.painter().rect_filled(dash, 1.0, *colour);
            ui.add(egui::Label::new(&c.label).truncate());
        });
        let text = match when.map(|day| alive(c, day)) {
            Some(Some(a)) => format!("{:.0}% alive", 100.0 * a),
            Some(None) => "nobody followed this long".into(),
            None => format!(
                "{}, {}",
                many(c.patients, "patient"),
                many(c.deaths, "death")
            ),
        };
        let text = RichText::new(text).small().color(tokens::TEXT_SECONDARY);
        ui.label(text);
    }
    ui.weak(match when {
        Some(day) => format!("At {:.1} {name}", day / days),
        None => format!(
            "{}{} of follow-up.{}",
            name[..1].to_uppercase(),
            &name[1..],
            if ticked {
                " A tick is a patient whose follow-up ended there, alive."
            } else {
                ""
            }
        ),
    });
    egui::ScrollArea::horizontal()
        .id_salt("followed")
        .show(ui, |ui| {
            egui::Grid::new("still-followed")
                .spacing([16.0, 3.0])
                .show(ui, |ui| {
                    ui.weak(format!("Still followed at {one}"));
                    for t in &ticks {
                        ui.weak(num(*t));
                    }
                    ui.end_row();
                    for c in &s.curves {
                        ui.label(&c.label);
                        for t in &ticks {
                            ui.label(followed(c, t * days).to_string());
                        }
                        ui.end_row();
                    }
                });
        });
    let mut notes = Vec::new();
    if let Some(p) = s.p {
        notes.push(if p < 0.001 {
            "Log-rank p < 0.001.".to_owned()
        } else {
            format!("Log-rank p = {:.*}.", if p < 0.1 { 3 } else { 2 }, p)
        });
    }
    notes.push("Kaplan-Meier estimate, not adjusted for age, treatment or anything else.".into());
    if s.curves.iter().any(|c| c.patients < 10) {
        notes.push("Groups of fewer than 10 patients say little.".into());
    }
    if s.no_group > 0 {
        notes.push(format!(
            "Not in a curve: {} whose value is not stated, is one of several, or is a rare one.",
            many(s.no_group, "patient")
        ));
    }
    if s.unknown > 0 {
        notes.push(format!(
            "Without a follow-up time or vital status: {}.",
            many(s.unknown, "patient")
        ));
    }
    ui.weak(notes.join(" "));
}

// ---- Patients ----

pub fn patients(ui: &mut Ui, p: &mut Session, pending: &mut Vec<Edit>) {
    if !has_data(ui, p, pending) {
        return;
    }
    if let Some(open) = p.ui.patients.open.clone() {
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| patient(ui, p, &open, pending));
        return;
    }
    across(ui, p);
    let library = p.library_view;
    filter_line(ui, &mut p.ui.patients);
    left_out(ui, p, pending);
    imageless(ui, &p.ui.patients);
    old_counts(ui, p);
    measured_line(ui, &mut p.ui.patients);
    namesakes(ui, &p.ui.patients);
    let u = &mut p.ui.patients;
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut u.who.text)
                .hint_text("Find a patient by name")
                .desired_width(220.0),
        )
        .accessible_name("Find a patient by name");
        if !cfg!(target_arch = "wasm32")
            && ui
                .button("Save as a table…")
                .on_hover_text("Every patient who fits, as CSV, with a row for each scan or slide that was measured")
                .clicked()
        {
            pending.push(("clinical.export", json!({})));
        }
    });
    ui.add_space(6.0);
    let Some(sum) = &u.sum else {
        return;
    };
    if u.list.is_empty() {
        ui.weak("No patient fits.");
        return;
    }
    let several = u.list.iter().any(|p| p.study != u.list[0].study);
    // Each column: the field, its heading, how wide, whether it is numbers.
    let mut columns: Vec<(&str, String, f32, bool)> = vec![("", "Patient".into(), 150.0, false)];
    if several {
        columns.push(("study", "Study".into(), 120.0, false));
    }
    if library {
        columns.push(("projects", "Projects".into(), 170.0, false));
    }
    columns.push(("images", "Images".into(), 130.0, false));
    for c in sum.charts.iter().filter(|c| c.field != STUDY) {
        let number = !c.bins.is_empty();
        let name = if c.unit.is_empty() || !number {
            c.label.clone()
        } else {
            format!("{} ({})", c.label, c.unit)
        };
        let wide = (name.chars().count() as f32 * 7.6 + 26.0).clamp(80.0, 260.0);
        // Room for what is said beside a measured number.
        let wide = match measured::is_measured(&c.field) {
            true => wide.max(190.0),
            false => wide,
        };
        columns.push((
            &c.field,
            name,
            wide.max(if number { 80.0 } else { 120.0 }),
            number,
        ));
    }
    let total: f32 = columns.iter().map(|c| c.2).sum();
    let mut open = None;
    egui::ScrollArea::horizontal()
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.set_width(total.max(ui.available_width()));
            let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
            let mut x = head.left();
            for (id, name, wide, number) in &columns {
                let cell = Rect::from_min_size(pos2(x, head.top()), vec2(*wide, ROW))
                    .shrink2(vec2(6.0, 0.0));
                x += wide;
                if ["study", "projects", "images"].contains(id) {
                    put(
                        ui,
                        cell,
                        *number,
                        egui::Label::new(RichText::new(name).strong()),
                    );
                    continue;
                }
                let now = u.sort == *id;
                let arrow = match (now, u.down) {
                    (false, _) => "",
                    (_, true) => " ↓",
                    _ => " ↑",
                };
                let text = RichText::new(format!("{name}{arrow}")).strong();
                let label = egui::Label::new(text).truncate().sense(Sense::click());
                let r = put(ui, cell, *number, label).on_hover_text("Sort by this");
                if r.clicked() {
                    u.down = now && !u.down;
                    u.sort = (*id).to_owned();
                }
            }
            ui.separator();
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .max_height(ui.available_height() - 26.0)
                .show_rows(ui, ROW, u.list.len(), |ui, rows| {
                    for i in rows {
                        let one = &u.list[i];
                        let (row, _) =
                            ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
                        if i % 2 == 1 {
                            ui.painter()
                                .rect_filled(row, 0.0, ui.visuals().faint_bg_color);
                        }
                        let mut x = row.left();
                        for (id, _, wide, number) in &columns {
                            let cell = Rect::from_min_size(pos2(x, row.top()), vec2(*wide, ROW))
                                .shrink2(vec2(6.0, 0.0));
                            x += wide;
                            let text = match *id {
                                "" => {
                                    let link = egui::Label::new(RichText::new(&one.id).underline())
                                        .truncate()
                                        .sense(Sense::click());
                                    if put(ui, cell, false, link)
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .clicked()
                                    {
                                        open = Some(which(one));
                                    }
                                    continue;
                                }
                                "study" if !one.namesakes.is_empty() && one.study.is_empty() => {
                                    RichText::new("No public study")
                                }
                                "study" => RichText::new(&one.study),
                                "projects" => RichText::new(places(one)),
                                "images" => {
                                    RichText::new(images(one.slides.len(), one.scans.len()))
                                }
                                id => match cell_text(one, id) {
                                    None => RichText::new("–").weak(),
                                    Some((text, false)) => RichText::new(text).italics().weak(),
                                    Some((text, true)) => RichText::new(text),
                                },
                            };
                            let whole = text.text().to_owned();
                            let cut = egui::Label::new(text).truncate();
                            let r = put(ui, cell, *number, cut);
                            if measured::is_measured(id) {
                                r.on_hover_text(whole);
                            }
                        }
                    }
                });
            ui.add_space(4.0);
            let measures = &u.ask.measures;
            ui.weak(format!(
                "A dash is not stated or not measured. {}Each scan or slide has its own number. Italics are as published, not comparable.",
                match (measures.measured.is_empty(), measures.checked) {
                    (true, _) => "",
                    (false, true) => "“Not checked” was measured, but no person checked it, so its number is left out. ",
                    (false, false) => "“Not checked”: no person has checked the outline or the cells it was measured on. ",
                },
            ));
        });
    if open.is_some() {
        u.open = open;
    }
}

fn places(p: &Patient) -> String {
    let names: Vec<&str> = p.projects.iter().map(|p| p.name.as_str()).collect();
    names.join(", ")
}

/// What tells a patient from the others: their study, their name and, in the
/// library, a project they are in.
fn which(p: &Patient) -> Which {
    let at = p.projects.first().map(|p| p.id.clone());
    (p.study.clone(), p.id.clone(), at.unwrap_or_default())
}

fn put(ui: &mut Ui, cell: Rect, right: bool, label: egui::Label) -> egui::Response {
    let layout = if right {
        egui::Layout::right_to_left(Align::Center)
    } else {
        egui::Layout::left_to_right(Align::Center)
    };
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(cell).layout(layout));
    child.add(label)
}

/// A patient's values of a field: their own, or else those of their samples.
/// `false` for words that can't be compared.
fn cell_text(p: &Patient, id: &str) -> Option<(String, bool)> {
    if measured::is_measured(id) {
        let its = p.measured.iter().filter(|m| m.field == id);
        let plain = |m: &Measurement| {
            let shown = m.shown.strip_suffix(&m.unit).unwrap_or(&m.shown);
            shown.trim_end().to_owned()
        };
        let said: Vec<String> = its.map(plain).collect();
        let said = said.join("; ");
        // Those that nobody checked were measured all the same.
        let beside = measured::remarks(p, id).join(", ");
        let text = match (said.is_empty(), beside.is_empty()) {
            (true, true) => return None,
            (true, false) => beside,
            (false, true) => said,
            (false, false) => format!("{said} ({beside})"),
        };
        return Some((text, true));
    }
    let of =
        |all: &[Value]| -> Vec<Value> { all.iter().filter(|v| v.field == id).cloned().collect() };
    let own = of(&p.values);
    let all = if own.iter().any(|v| v.value.is_some()) {
        own
    } else {
        let theirs: Vec<Value> = p.samples.iter().flat_map(|s| of(&s.values)).collect();
        if theirs.is_empty() { own } else { theirs }
    };
    let number = patina_core::clinical::field(id)
        .is_some_and(|f| f.kind == patina_core::clinical::Kind::Number);
    let mut good: Vec<String> = Vec::new();
    for v in &all {
        // The heading has a number's unit.
        let shown = if number {
            v.value.clone()
        } else {
            v.shown.clone().or(v.value.clone())
        };
        if let Some(s) = shown.filter(|s| v.value.is_some() && !good.contains(s)) {
            good.push(s);
        }
    }
    if good.is_empty() {
        return all.first().map(|v| (v.published.clone(), false));
    }
    Some((good.join(if number { "; " } else { ", " }), true))
}

// ---- one patient ----

/// What the tables say of a patient or sample. `treated`: where the tables
/// that say they were treated stand among those below, and what they are
/// called; the one clicked is given back. The one shared field about treatment
/// is only about what came before surgery or sampling, so without these its
/// "No" would read as untreated.
fn facts(ui: &mut Ui, id: &str, values: &[Value], treated: &[(usize, String)]) -> Option<usize> {
    let mut show = None;
    let mut treatments = |ui: &mut Ui| {
        for (i, (at, table)) in treated.iter().enumerate() {
            ui.weak(if i == 0 { "Treatments" } else { "" });
            let link = ui.link(format!("Listed in {table}"));
            if link.on_hover_text("Open the table below").clicked() {
                show = Some(*at);
            }
            ui.end_row();
        }
    };
    let prior = |v: &Value| v.field == clinical_stats::PRIOR_TREATMENT;
    let after = values
        .iter()
        .position(prior)
        .or(values.len().checked_sub(1));
    egui::Grid::new(("facts", id))
        .num_columns(3)
        .spacing([24.0, 5.0])
        .striped(true)
        .show(ui, |ui| {
            if values.is_empty() {
                treatments(ui);
            }
            for (i, v) in values.iter().enumerate() {
                ui.weak(&v.label);
                let mut notes: Vec<String> = Vec::new();
                match (&v.value, &v.shown) {
                    (None, _) => {
                        ui.label(RichText::new(&v.published).italics());
                        notes.push("as published; it can't be compared".into());
                    }
                    (Some(value), shown) => {
                        let shown = shown.as_ref().unwrap_or(value);
                        ui.label(shown);
                        if !v.detail.is_empty() {
                            notes.push(v.detail.clone());
                        }
                        if !v.published.eq_ignore_ascii_case(shown)
                            && !shown.starts_with(&format!("{} ", v.published))
                        {
                            notes.push(format!("published as “{}”", v.published));
                        }
                    }
                }
                if prior(v) && v.value.as_deref() == Some("no") {
                    notes.push(clinical_stats::PRIOR_TREATMENT_NO.into());
                }
                ui.horizontal(|ui| {
                    ui.weak(notes.join("; "));
                    if !v.differs.is_empty() {
                        ui.colored_label(
                            tokens::WARNING,
                            format!("Another table says {}", v.differs.join(", ")),
                        );
                    }
                });
                ui.end_row();
                if Some(i) == after {
                    treatments(ui);
                }
            }
        });
    show
}

fn patient(ui: &mut Ui, p: &mut Session, open: &Which, pending: &mut Vec<Edit>) {
    let (study, id) = (open.0.as_str(), open.1.as_str());
    let u = &p.ui.patients;
    let Some(Ok(d)) = &u.data else {
        return;
    };
    let same = |x: &&Patient| which(x) == *open;
    let one = d.patients.iter().find(same).cloned();
    let at = u.list.iter().position(|x| same(&x));
    let next = |i: usize| u.list.get(i).map(which);
    let (before, after) = at.map_or((None, None), |i| {
        (i.checked_sub(1).and_then(next), next(i + 1))
    });
    let (n, all) = (u.list.len(), u.who.everyone());
    // In the library, only what the patient's own projects say.
    let published = one.as_ref().map(|one| {
        let theirs = |at: &Option<Place>| at.as_ref().is_none_or(|at| one.projects.contains(at));
        let tables: Vec<Table> = d
            .tables
            .iter()
            .filter(|(at, _)| theirs(at))
            .map(|(_, t)| t.clone())
            .collect();
        clinical_stats::published(&tables, one)
    });
    let scans: Vec<(String, String)> = one
        .iter()
        .flat_map(|o| &o.scans)
        .map(|key| {
            let known = d
                .scans
                .iter()
                .flat_map(|s| &s.scans)
                .find(|s| s.key == *key);
            let name = known.map_or_else(
                || "Study in the server's archive".to_owned(),
                |s| {
                    let mut said = vec![s.modality.clone(), s.name.clone()];
                    if s.images > 0 {
                        said.push(many(s.images as usize, "image"));
                    }
                    said.retain(|t| !t.is_empty());
                    said.join(", ")
                },
            );
            (key.clone(), name)
        })
        .collect();
    let mut go = None;
    ui.horizontal(|ui| {
        if ui.button("All patients").clicked() {
            go = Some(None);
        }
        if let Some(at) = at {
            ui.add_space(12.0);
            for (name, to) in [("Previous", before), ("Next", after)] {
                if ui
                    .add_enabled(to.is_some(), egui::Button::new(name))
                    .clicked()
                {
                    go = Some(to);
                }
            }
            ui.weak(format!(
                "{} of {}{}",
                at + 1,
                grouped(n),
                if all { "" } else { " that fit" }
            ));
        }
    });
    if let Some(to) = go {
        p.ui.patients.open = to;
    }
    ui.add_space(4.0);
    ui.heading(id);
    if !study.is_empty() {
        ui.weak(study);
    }
    let Some(one) = one else {
        ui.label("This patient isn't in the project any more.");
        return;
    };
    if !one.projects.is_empty() {
        ui.weak(format!("In {}", places(&one)));
    }
    if !one.namesakes.is_empty() {
        let its = |s: &String| clinical_stats::study_said(s).to_owned();
        let others: Vec<String> = one.namesakes.iter().map(its).collect();
        ui.colored_label(
            crate::theme::tokens::WARNING,
            format!(
                "This patient is from {}. The project has another patient with this name, from {}. They may be the same person. Patina can't tell, so it counts each as a patient.",
                clinical_stats::study_said(study),
                others.join(" and one from ")
            ),
        );
    }
    ui.add_space(4.0);
    let mut published = published.unwrap_or_default();
    published.sort_by_key(|t| !t.measured);
    let name = |t: &clinical_stats::Published| match t.sample.as_str() {
        "" => t.table.clone(),
        sample => format!("{}, sample {sample}", t.table),
    };
    let its = published.iter().enumerate().filter(|(_, t)| t.treatments);
    let treated: Vec<(usize, String)> = its.map(|(i, t)| (i, name(t))).collect();
    if one.values.is_empty() && treated.is_empty() {
        ui.weak("No table says anything about this patient that can be compared with others.");
    }
    let show = facts(ui, id, &one.values, &treated);
    ui.add_space(12.0);
    title(ui, &images(one.slides.len(), one.scans.len()));
    let project = p.id.to_string();
    let server = p.server_url.clone();
    let open_scan = |key: &str| {
        let args = match key.strip_prefix("study:") {
            Some(uid) => json!({ "project": project, "study": uid, "server": server }),
            None => json!({ "source": key, "project": project }),
        };
        ("series.open", args)
    };
    for (key, name) in &scans {
        if ui.button(name).on_hover_text("Open this scan").clicked() {
            pending.push(open_scan(key));
        }
    }
    let slides: Vec<_> = one
        .slides
        .iter()
        .filter_map(|s| p.slide(s).cloned())
        .collect();
    let mut budget = 4;
    ui.horizontal_wrapped(|ui| {
        for s in &slides {
            let (rect, r) = ui.allocate_exact_size(vec2(140.0, 162.0), Sense::click());
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &s.name));
            let ctx = ui.ctx().clone();
            crate::project_ui::paint_card(
                ui,
                p,
                &ctx,
                s,
                rect,
                r.hovered() || r.has_focus(),
                &mut budget,
            );
            if r.on_hover_text(&s.name).clicked() {
                pending.push(("project.open-slide", json!({ "slide": s.id.to_string() })));
            }
        }
    });
    for s in one.samples.iter().filter(|s| !s.values.is_empty()) {
        ui.add_space(10.0);
        title(ui, &format!("Sample {}", s.id));
        facts(ui, &s.id, &s.values, &[]);
    }
    for (i, t) in published.iter().enumerate() {
        if i == 0 || published[i - 1].measured != t.measured {
            ui.add_space(12.0);
            title(
                ui,
                if t.measured {
                    "Measured"
                } else {
                    "As published"
                },
            );
        }
        let header = egui::CollapsingHeader::new(format!(
            "{} ({}{})",
            name(t),
            match t.rows.len() {
                0 => many(t.values.len(), "value"),
                n => many(n, "row"),
            },
            if t.changed {
                ", counted before the cells changed"
            } else {
                ""
            }
        ))
        .id_salt((id, i))
        .open((show == Some(i)).then_some(true))
        .show(ui, |ui| {
            if t.changed {
                ui.colored_label(
                    crate::theme::tokens::WARNING,
                    "The cells on this slide have changed since they were counted.",
                );
            }
            egui::Grid::new((id, i, "published"))
                .num_columns(2)
                .striped(true)
                .show(ui, |ui| {
                    for (column, value) in &t.values {
                        let (read, whole) = as_read(t, value);
                        ui.weak(column);
                        let on = (*column == t.image_column).then_some(t.image.as_str());
                        let slide = on.filter(|i| slides.iter().any(|s| s.id == **i));
                        let scan = on.filter(|i| scans.iter().any(|(key, _)| key == i));
                        if (slide.or(scan)).is_none() {
                            let r = ui.add(egui::Label::new(read).wrap());
                            if let Some(whole) = whole {
                                r.on_hover_text(whole);
                            }
                        } else if ui.link(value).on_hover_text("Open it").clicked() {
                            pending.push(match slide {
                                Some(s) => ("project.open-slide", json!({ "slide": s })),
                                None => open_scan(&t.image),
                            });
                        }
                        ui.end_row();
                    }
                });
            if !t.columns.is_empty() {
                rows(ui, t);
            } else if !t.rows.is_empty() {
                ui.weak(format!("All {} rows say the same.", t.rows.len()));
            }
            if t.measured {
                ui.weak(format!("{}. For research, not for care.", t.origin.from));
            } else {
                for n in &t.notes {
                    ui.weak(n);
                }
                ui.horizontal_wrapped(|ui| origin(ui, &t.origin));
            }
        });
        if show == Some(i) {
            header.header_response.scroll_to_me(Some(Align::TOP));
        }
    }
}

/// How many decimals a number in a table has; none for words, versions and
/// dates.
fn decimals(text: &str) -> usize {
    let text = text.trim();
    let plain = |c: char| c.is_ascii_digit() || "+-.eE".contains(c);
    if !text.chars().all(plain) || text.parse::<f64>().is_err() {
        return 0;
    }
    let part = text.split(['e', 'E']).next().unwrap_or_default();
    part.split_once('.').map_or(0, |(_, after)| after.len())
}

/// A number rounded to read, as the browser's pages write it (`num` in
/// `web-shell/src/lib/numbers.js`).
fn rounded(n: f64) -> String {
    if n != 0.0 && n.abs() < 0.1 {
        let three: f64 = format!("{n:.2e}").parse().unwrap_or(n);
        return if three.abs() < 1e-6 {
            format!("{three:e}")
        } else {
            three.to_string()
        };
    }
    let text = num(n);
    let (sign, text) = match text.strip_prefix('-') {
        Some(t) => ("-", t),
        None => ("", text.as_str()),
    };
    let (whole, rest) = text.split_at(text.find('.').unwrap_or(text.len()));
    let whole = whole.parse().map_or_else(|_| whole.to_owned(), grouped);
    format!("{sign}{whole}{rest}")
}

/// What a table says as a patient's page shows it, and the whole of it where
/// it was made shorter. A number that Patina measured is rounded like those
/// in the list of patients. One that someone published stays as they wrote
/// it, but for what a computer's arithmetic left behind: 12.340000000000001
/// is 12.34. The same rules as in `web-shell/src/lib/numbers.js`.
fn as_read(t: &clinical_stats::Published, text: &str) -> (String, Option<String>) {
    let n = decimals(text);
    let number = || text.trim().parse::<f64>().unwrap_or_default();
    let read = if t.measured && n > 2 {
        rounded(number())
    } else if !t.measured && n >= 12 {
        let near: f64 = format!("{:.11e}", number()).parse().unwrap_or_default();
        let near = near.to_string();
        if decimals(&near) + 5 < n {
            near
        } else {
            text.to_owned()
        }
    } else {
        text.to_owned()
    };
    let whole = (read != text).then(|| text.to_owned());
    (read, whole)
}

/// The rows a table has for one patient, in the columns that differ. Drawn
/// inside the table's own header, so its ids are its own.
fn rows(ui: &mut Ui, t: &clinical_stats::Published) {
    ui.add_space(6.0);
    egui::ScrollArea::both()
        .id_salt("rows")
        .max_height(360.0)
        .show(ui, |ui| {
            egui::Grid::new("rows").striped(true).show(ui, |ui| {
                for c in &t.columns {
                    ui.weak(c);
                }
                ui.end_row();
                for row in &t.rows {
                    for v in row {
                        let (read, whole) = as_read(t, v);
                        let r = ui.label(read);
                        if let Some(whole) = whole {
                            r.on_hover_text(whole);
                        }
                    }
                    ui.end_row();
                }
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_ranges_read_as_words() {
        assert_eq!(many(1, "patient"), "1 patient");
        assert_eq!(many(12_345, "patient"), "12,345 patients");
        assert_eq!(range(40.0, 50.0, "years"), "40 to under 50 years");
        assert_eq!(range(0.25, 0.5, ""), "0.25 to under 0.5");
        assert_eq!(images(2, 1), "1 scan and 2 slides");
    }

    /// The same numbers as in `web-shell/src/lib/numbers.test.js` (#1159).
    #[test]
    fn a_patients_page_rounds_as_the_browser_does() {
        let of = |measured: bool| -> clinical_stats::Published {
            let table = patina_core::clinical::Table {
                measured: measured.then(Default::default),
                rows: vec![patina_core::clinical::Row {
                    patient: "P1".into(),
                    sample: String::new(),
                    values: Vec::new(),
                }],
                ..Default::default()
            };
            let patient: Patient =
                serde_json::from_value(json!({ "id": "P1", "slides": [""], "values": [] }))
                    .unwrap();
            clinical_stats::published(&[table], &patient).remove(0)
        };
        for (from, to) in [
            ("39.23076923076923", "39.2"),
            ("12.340000000000001", "12.3"),
            ("1.23456789", "1.23"),
            ("0.012345678", "0.0123"),
            ("12345.678901", "12,345.7"),
            ("-0.30000000000000004", "-0.3"),
            ("1.2345e-7", "1.23e-7"),
            ("12.34", "12.34"),
            ("1.0", "1.0"),
            ("1.2.826.0.1.3680043", "1.2.826.0.1.3680043"),
            ("v0.123456", "v0.123456"),
            ("2026-12-31", "2026-12-31"),
        ] {
            let (read, whole) = as_read(&of(true), from);
            assert_eq!(read, to);
            assert_eq!(whole.is_some(), from != to, "{from}");
        }
        for (from, to) in [
            ("12.340000000000001", "12.34"),
            ("0.30000000000000004", "0.3"),
            ("2.6999999999999997", "2.7"),
            ("3.141592653589793", "3.141592653589793"),
            ("1.23456789", "1.23456789"),
            ("1.50", "1.50"),
            ("III", "III"),
        ] {
            assert_eq!(as_read(&of(false), from).0, to);
        }
    }

    #[test]
    fn several_numbers_are_apart_and_the_unchecked_are_said() {
        let number = |shown: &str| -> Measurement {
            serde_json::from_value(json!({
                "field": "measured:t/n", "label": "N", "unit": "mm³", "value": "1", "shown": shown,
                "image": "i", "about": "", "outlined_by": "", "outlined": "", "checked": "yes",
                "checks": "", "by": "",
            }))
            .unwrap()
        };
        let mut p: Patient =
            serde_json::from_value(json!({ "id": "P1", "slides": [], "values": [] })).unwrap();
        let said = |p: &Patient| cell_text(p, "measured:t/n").map(|c| c.0);
        assert_eq!(said(&p), None);
        p.unchecked.insert("measured:t/n".into(), 2);
        assert_eq!(said(&p).unwrap(), "not checked");
        p.measured = vec![number("1144 mm³"), number("1355 mm³")];
        assert_eq!(said(&p).unwrap(), "1144; 1355 (2 more not checked)");
        p.unchecked.clear();
        assert_eq!(said(&p).unwrap(), "1144; 1355");
        // #1139, #1152
        p.measured[0].checked = measured::Checked::No;
        p.measured[1].changed = true;
        assert_eq!(
            said(&p).unwrap(),
            "1144; 1355 (1 of 2 not checked, 1 of 2 counted before cells changed)"
        );
        p.measured.pop();
        assert_eq!(said(&p).unwrap(), "1144 (not checked)");
    }

    #[test]
    fn a_curve_is_read_between_its_steps() {
        let c = Curve {
            label: String::new(),
            value: String::new(),
            patients: 3,
            deaths: 1,
            steps: vec![(0.0, 1.0), (10.0, 0.5), (30.0, 0.5)],
            died: vec![10.0],
            censored: vec![20.0, 30.0],
        };
        assert_eq!(alive(&c, 9.0), Some(1.0));
        assert_eq!(alive(&c, 10.0), Some(0.5));
        assert_eq!(alive(&c, 31.0), None);
        assert_eq!((followed(&c, 0.0), followed(&c, 10.5)), (3, 2));
    }
}
