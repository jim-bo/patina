//! The dialogs that import patient and sample data: what a table would add,
//! before anything is stored.

use std::collections::BTreeSet;

use eframe::egui::{self, RichText};
use patina_api::{Value, json};
use patina_core::clinical::catalog_of;

use crate::project::Session;

const ERROR: egui::Color32 = crate::theme::tokens::ERROR;

pub struct ClinicalDialog {
    /// The file, or `None` for what the studies published.
    path: Option<String>,
    /// The column that names the patient and the study the table is about,
    /// when the person chose them.
    patient: Option<String>,
    study: Option<String>,
    /// Columns that may identify a person, to import all the same.
    keep: BTreeSet<String>,
    /// Suggested columns the person does not want.
    unwanted: BTreeSet<String>,
    /// Once a column was matched by hand: it, and those the table had.
    matched: Vec<Value>,
    /// The next one, while it is being chosen.
    choice: (String, String),
    plan: Result<Value, String>,
    refresh: bool,
}

impl ClinicalDialog {
    pub fn new(path: Option<String>) -> Self {
        Self {
            path,
            patient: None,
            study: None,
            keep: BTreeSet::new(),
            unwanted: BTreeSet::new(),
            matched: Vec::new(),
            choice: Default::default(),
            plan: Ok(Value::Null),
            refresh: false,
        }
    }

    /// The command and arguments that say what this would add.
    pub fn question(&self) -> (&'static str, Value) {
        let mut args = self.args();
        args["dry_run"] = true.into();
        let id = match self.path {
            Some(_) => "clinical.import",
            None => "clinical.add-published",
        };
        (id, args)
    }

    /// Whether a choice in the dialog changes the answer.
    pub fn stale(&self) -> bool {
        self.refresh
    }

    pub fn answer(&mut self, plan: Result<Value, String>) {
        self.plan = plan;
        self.refresh = false;
    }

    fn args(&self) -> Value {
        let Some(path) = &self.path else {
            return json!({});
        };
        let mut args = json!({ "path": path, "keep": self.keep });
        if !self.matched.is_empty() {
            args["columns"] = self.matched.clone().into();
        }
        if let Some(p) = &self.patient {
            args["patient"] = p.clone().into();
        }
        if let Some(s) = &self.study {
            args["study"] = json!([s]);
        }
        args
    }
}

fn texts(v: &Value) -> Vec<&str> {
    v.as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// How many patients a plan finds, and what to know about it.
fn found(ui: &mut egui::Ui, plan: &Value) {
    let without = plan["without_row"].as_array().map_or(0, Vec::len);
    let matched = plan["matched"].as_u64().unwrap_or(0);
    ui.label(format!(
        "Patients of this project in the table: {matched} of {}. The table has {}.",
        matched + without as u64,
        plan["patients"],
    ));
    for w in texts(&plan["warnings"]) {
        ui.colored_label(ERROR, w);
    }
}

/// A column and the shared field it gives.
fn column(c: &Value) -> (String, String) {
    let detail = c["detail"].as_str().filter(|d| !d.is_empty());
    let line = format!(
        "{} from {}{}, stated in {} rows",
        c["label"].as_str().unwrap_or_default(),
        c["source"].as_str().unwrap_or_default(),
        detail.map(|d| format!(" ({d})")).unwrap_or_default(),
        c["fits"],
    );
    let unfit = texts(&c["unfit_values"]);
    let not = if unfit.is_empty() {
        String::new()
    } else {
        format!(
            "Can't be compared in {} of the rows: {}",
            c["unfit"],
            unfit.join(", ")
        )
    };
    (line, not)
}

pub fn dialogs(ctx: &egui::Context, p: &mut Session, pending: &mut Vec<(&'static str, Value)>) {
    let mut studies: Vec<String> = p
        .slides
        .iter()
        .filter_map(|s| catalog_of(s).map(str::to_owned))
        .collect();
    studies.sort();
    studies.dedup();
    let Some(d) = &mut p.ui.clinical_dialog else {
        return;
    };
    let title = match d.path {
        Some(_) => "Import patient data",
        None => "Add published patient data",
    };
    let mut close = crate::dialog::escape(ctx);
    crate::dialog::window(title, ctx)
        .default_width(520.0)
        .show(ctx, |ui| {
            let plan = d.plan.clone();
            // At once as tall as it may get: taking what room the window had
            // left the buttons below it no room of their own (#1039).
            let tallest = (crate::dialog::room(ctx).height() - 180.0).max(120.0);
            egui::ScrollArea::vertical()
                .min_scrolled_height(tallest)
                .max_height(tallest)
                .show(ui, |ui| match &plan {
                    Err(e) => {
                        ui.colored_label(ERROR, e);
                    }
                    Ok(plan) if d.path.is_some() => from_file(ui, d, plan, &studies),
                    Ok(plan) => published(ui, plan),
                });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let ready = plan.as_ref().is_ok_and(|p| match d.path {
                    Some(_) => p["matched"].as_u64() > Some(0),
                    None => ids(p).next().is_some(),
                });
                let label = if d.path.is_some() { "Import" } else { "Add" };
                if ui
                    .add_enabled(ready, crate::theme::primary_button(label))
                    .clicked()
                    && let Ok(plan) = &plan
                {
                    let mut args = d.args();
                    if d.path.is_some() {
                        args["columns"] = wanted(d, plan);
                        pending.push(("clinical.import", args));
                    } else {
                        args["tables"] = ids(plan).collect();
                        pending.push(("clinical.add-published", args));
                    }
                    close = true;
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });
    if close {
        p.ui.clinical_dialog = None;
    }
}

/// The published tables that can be added.
fn ids(plan: &Value) -> impl Iterator<Item = Value> {
    let all = plan["tables"].as_array().into_iter().flatten();
    all.filter(|t| t["error"].is_null())
        .map(|t| t["table"].clone())
}

/// The columns a plan lists under `kind`, as an import takes them.
fn mapped<'a>(plan: &'a Value, kind: &str) -> impl Iterator<Item = Value> + use<'a> {
    plan[kind].as_array().into_iter().flatten().map(|c| {
        let mut out = json!({});
        for k in ["source", "field", "detail", "values", "scale"] {
            if !c[k].is_null() {
                out[k] = c[k].clone();
            }
        }
        out
    })
}

/// The mapping as the person left it.
fn wanted(d: &ClinicalDialog, plan: &Value) -> Value {
    let all = ["columns", "suggested"].into_iter().flat_map(|k| {
        let said = plan[k].as_array().into_iter().flatten();
        said.map(|c| column(c).0).zip(mapped(plan, k))
    });
    all.filter(|(line, _)| !d.unwanted.contains(line))
        .map(|(_, c)| c)
        .collect()
}

fn from_file(ui: &mut egui::Ui, d: &mut ClinicalDialog, plan: &Value, studies: &[String]) {
    ui.label(RichText::new(d.path.as_deref().unwrap_or_default()).small());
    let current = plan["patient_column"].as_str().unwrap_or_default();
    ui.horizontal(|ui| {
        ui.label("Patients are named in column");
        egui::ComboBox::from_id_salt("clinical-patient")
            .selected_text(current)
            .show_ui(ui, |ui| {
                for h in [current].into_iter().chain(texts(&plan["headers"])) {
                    if ui.selectable_label(h == current, h).clicked() && h != current {
                        d.patient = Some(h.to_owned());
                        d.refresh = true;
                    }
                }
            })
            .response
            .accessible_name("Patients are named in column");
    });
    if studies.len() > 1 {
        ui.horizontal(|ui| {
            ui.label("The table is about");
            let every = "every slide";
            egui::ComboBox::from_id_salt("clinical-study")
                .selected_text(d.study.as_deref().unwrap_or(every))
                .show_ui(ui, |ui| {
                    for s in std::iter::once(None).chain(studies.iter().map(Some)) {
                        let label = s.map_or(every, String::as_str);
                        if ui.selectable_label(d.study.as_ref() == s, label).clicked() {
                            d.study = s.cloned();
                            d.refresh = true;
                        }
                    }
                })
                .response
                .accessible_name("The table is about");
        });
    }
    found(ui, plan);
    for i in plan["identifying"].as_array().into_iter().flatten() {
        let name = i["column"].as_str().unwrap_or_default();
        let mut keep = d.keep.contains(name);
        if ui
            .checkbox(&mut keep, format!("Import {name} all the same"))
            .on_hover_text("Only if you know that it identifies nobody")
            .changed()
        {
            if keep {
                d.keep.insert(name.to_owned());
            } else {
                d.keep.remove(name);
            }
            d.refresh = true;
        }
    }
    let columns: Vec<&Value> = ["columns", "suggested"]
        .iter()
        .flat_map(|k| plan[k].as_array().into_iter().flatten())
        .collect();
    ui.add_space(6.0);
    if columns.is_empty() {
        ui.weak("No column looks like a field that can be compared with other studies.");
    } else {
        ui.label("Compare with other studies:");
    }
    for c in columns {
        let (line, not) = column(c);
        let mut on = !d.unwanted.contains(&line);
        if ui.checkbox(&mut on, &line).changed() {
            if on {
                d.unwanted.remove(&line);
            } else {
                d.unwanted.insert(line);
            }
        }
        if !not.is_empty() {
            ui.weak(not);
        }
    }
    match_by_hand(ui, d, plan);
    ui.add_space(6.0);
    ui.weak(format!(
        "All {} columns are kept as they are in the file.",
        texts(&plan["headers"]).len()
    ));
}

/// Say which field another column gives.
fn match_by_hand(ui: &mut egui::Ui, d: &mut ClinicalDialog, plan: &Value) {
    let used: Vec<&str> = ["columns", "suggested"]
        .iter()
        .flat_map(|k| plan[k].as_array().into_iter().flatten())
        .flat_map(|c| [&c["source"], &c["field"]])
        .filter_map(Value::as_str)
        .collect();
    let free: Vec<&str> = texts(&plan["headers"])
        .into_iter()
        .filter(|h| !used.contains(h))
        .collect();
    if free.is_empty() {
        return;
    }
    ui.horizontal(|ui| {
        let (source, field) = &mut d.choice;
        ui.label("Another column");
        let shown = |s: &str| if s.is_empty() { "Choose…" } else { s }.to_owned();
        egui::ComboBox::from_id_salt("clinical-other")
            .selected_text(shown(source))
            .show_ui(ui, |ui| {
                for h in free {
                    ui.selectable_value(source, h.to_owned(), h);
                }
            })
            .response
            .accessible_name("Another column");
        ui.label("is");
        let all = patina_core::clinical::fields();
        let label = all.iter().find(|f| f.id == *field).map_or("", |f| &f.label);
        egui::ComboBox::from_id_salt("clinical-field")
            .selected_text(shown(label))
            .show_ui(ui, |ui| {
                for f in all.iter().filter(|f| !used.contains(&f.id.as_str())) {
                    ui.selectable_value(field, f.id.clone(), &f.label)
                        .on_hover_text(&f.about);
                }
            })
            .response
            .accessible_name("The field it is");
        let ready = !source.is_empty() && !field.is_empty();
        if ui.add_enabled(ready, egui::Button::new("Match")).clicked() {
            let (source, field) = std::mem::take(&mut d.choice);
            d.matched = mapped(plan, "columns").collect();
            d.matched.push(json!({ "source": source, "field": field }));
            d.refresh = true;
        }
    });
}

fn published(ui: &mut egui::Ui, plan: &Value) {
    for t in plan["tables"].as_array().into_iter().flatten() {
        let text = |k: &str| t[k].as_str().unwrap_or_default();
        ui.label(RichText::new(text("name")).strong());
        if t["error"].is_null() {
            found(ui, &t["plan"]);
            let mut fields: Vec<&str> = Vec::new();
            for c in t["plan"]["columns"].as_array().into_iter().flatten() {
                let l = c["label"].as_str().unwrap_or_default();
                if !fields.contains(&l) {
                    fields.push(l);
                }
            }
            if !fields.is_empty() {
                ui.label(format!("Can be compared: {}.", fields.join(", ")));
            }
            for n in texts(&t["notes"]) {
                ui.label(n);
            }
        } else {
            ui.colored_label(ERROR, text("error"));
        }
        ui.horizontal_wrapped(|ui| {
            ui.weak(format!("Licence: {}.", text("licence")));
            ui.hyperlink_to("Publisher's page", text("page"));
        });
        ui.weak(text("citation"));
        ui.add_space(8.0);
    }
}
