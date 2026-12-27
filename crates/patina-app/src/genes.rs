//! Gene counts of cells: listing the genes, colouring the cells by one of
//! them or by any other measurement, and opening the folder of a Xenium run
//! with the cells its software found.
//!
//! The counts are kept by [`patina_core::genes`], and Xenium's files are
//! read by `patina_analysis::xenium`.

use std::sync::Arc;

use egui::{Rect, Sense, Vec2};
use patina_api::{Command, CommandResult, Extension, Layer, Menu, Registry, Viewer, json};
use patina_core::genes::{ColorBy, Genes, is_counts};
use serde_json::Value;

use crate::annotate::Edit;
use crate::explore_ui::{color_bar, fmt_num, ramp};

/// How many genes and measurements the menu shows at a time.
const LISTED: usize = 12;

/// What the layer list shows of how the cells are coloured.
#[derive(Default)]
pub struct Coloring {
    pub by: Option<ColorBy>,
    pub genes: Option<Arc<Genes>>,
    /// The measurements there are.
    pub columns: Vec<String>,
    /// The Xenium run that the image is of, while its cells are not on it.
    pub offer: Option<String>,
}

/// "EPCAM" for "Gene: EPCAM"; other measurements as they are.
fn short(column: &str) -> &str {
    column.strip_prefix("Gene: ").unwrap_or(column)
}

/// The ends of the scale, as text. Cells over the top have the brightest
/// colour too, so the top says "or more".
fn ends(by: &ColorBy) -> [String; 2] {
    let text = |v: f32| {
        if v.fract() == 0.0 {
            format!("{v:.0}")
        } else {
            fmt_num(f64::from(v))
        }
    };
    [text(by.min), format!("{} or more", text(by.max))]
}

/// "Gene: EPCAM (transcripts per cell)".
fn title(by: &ColorBy) -> String {
    let unit = if is_counts(&by.column) {
        " (transcripts per cell)"
    } else {
        ""
    };
    format!("{}{unit}", by.column)
}

/// The key to the colours, over the image at its bottom left; `up` moves it
/// over another.
pub fn legend(painter: &egui::Painter, by: &ColorBy, canvas: Rect, up: bool) {
    let y = if up { -154.0 } else { -102.0 };
    let o = canvas.left_bottom() + Vec2::new(12.0, y);
    let [min, max] = ends(by);
    color_bar(painter, o, &title(by), [&min, &max]);
}

/// The row of a detection card that says what the colours mean, with the
/// menu to choose something else.
pub fn color_row(ui: &mut egui::Ui, c: &Coloring, run: &mut Vec<Edit>) {
    if c.genes.is_none() && c.columns.is_empty() {
        return;
    }
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Colour by").small().weak());
        let now = c.by.as_ref().map_or("Class", |b| short(&b.column));
        let label = crate::icons::with_caret(ui, now);
        let config = egui::containers::menu::MenuConfig::new()
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        egui::containers::menu::MenuButton::new(label)
            .config(config)
            .ui(ui, |ui| menu(ui, c, run))
            .0
            .accessible_name(format!("Colour by {now}"))
            .on_hover_text("What the colours of the cells show");
    });
    let Some(by) = &c.by else { return };
    let width = ui.available_width().min(180.0);
    let (bar, _) = ui.allocate_exact_size(Vec2::new(width, 8.0), Sense::hover());
    ui.painter().add(ramp(bar));
    let [min, max] = ends(by);
    ui.allocate_ui(Vec2::new(width, 14.0), |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(min).small().weak());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new(max).small().weak());
            });
        });
    });
    let what = if is_counts(&by.column) {
        "Transcripts per cell. Grey: not counted."
    } else {
        "Grey: no value."
    };
    ui.label(egui::RichText::new(what).small().weak());
}

fn menu(ui: &mut egui::Ui, c: &Coloring, run: &mut Vec<Edit>) {
    ui.set_min_width(200.0);
    let id = egui::Id::unique("color-cells-by");
    let mut find: String = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    let hint = if c.genes.is_some() {
        "Find a gene or measurement"
    } else {
        "Find a measurement"
    };
    let field = ui
        .add(
            egui::TextEdit::singleline(&mut find)
                .hint_text(hint)
                .desired_width(200.0),
        )
        .accessible_name(hint);
    if ui.memory(|m| m.focused().is_none()) {
        field.request_focus();
    }
    let mut chosen: Option<String> = None;
    let mut first: Option<String> = None;
    let part = find.trim().to_lowercase();
    if part.is_empty() && ui.selectable_label(c.by.is_none(), "Class").clicked() {
        chosen = Some("class".into());
    }
    let is = |column: &str| c.by.as_ref().is_some_and(|b| b.column == column);
    if let Some(g) = &c.genes {
        let found = g.search(&part, false, LISTED);
        let heading = match (part.is_empty(), found.is_empty()) {
            (true, _) => "Most found genes",
            (_, true) => "No gene of this panel has that in its name",
            _ => "Genes",
        };
        ui.label(egui::RichText::new(heading).small().weak());
        for f in found {
            let column = g.column(f);
            let one = &g.features()[f];
            let r = ui.selectable_label(is(&column), short(&column));
            let tip = format!(
                "{}: in {} of {} cells",
                one.id,
                crate::annotate::thousands(one.cells as usize),
                crate::annotate::thousands(g.len())
            );
            first.get_or_insert_with(|| column.clone());
            if r.on_hover_text(tip).clicked() {
                chosen = Some(column);
            }
        }
    }
    let other = |n: &&String| c.genes.is_none() || !is_counts(n);
    let fits = |n: &&String| n.to_lowercase().contains(&part);
    let columns: Vec<&String> = c.columns.iter().filter(other).filter(fits).collect();
    if !columns.is_empty() {
        ui.label(egui::RichText::new("Measurements").small().weak());
    }
    for n in columns.iter().take(LISTED) {
        first.get_or_insert_with(|| (*n).clone());
        if ui.selectable_label(is(n), *n).clicked() {
            chosen = Some((*n).clone());
        }
    }
    if columns.len() > LISTED {
        let more = columns.len() - LISTED;
        ui.weak(format!("{more} more: type a part of the name"));
    }
    if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !part.is_empty() {
        chosen = first;
    }
    if let Some(by) = chosen {
        run.push(("detections.color-by", json!({ "by": by })));
        find.clear();
        ui.close();
    }
    ui.data_mut(|d| d.insert_temp(id, find));
}

/// What `by` names: a measurement's column, or a gene of the counts, which
/// becomes one.
fn column_of(d: &mut patina_core::Detections, by: &str) -> Result<String, String> {
    if d.column_index(by).is_some() {
        return Ok(by.to_owned());
    }
    let genes = d.genes().cloned();
    if let Some(g) = &genes {
        let named = (0..g.features().len()).find(|&f| g.column(f) == by);
        if let Some(f) = named.or_else(|| g.find(by)) {
            return d.show_gene(f);
        }
    }
    let same = |c: &&String| c.eq_ignore_ascii_case(by);
    if let Some(c) = d.columns().iter().find(same) {
        return Ok(c.clone());
    }
    let mut like: Vec<String> = Vec::new();
    if let Some(g) = &genes {
        let found = g.search(by, true, 5);
        like.extend(found.iter().map(|&f| g.features()[f].name.clone()));
    }
    let has = |c: &&String| c.to_lowercase().contains(&by.to_lowercase());
    like.extend(d.columns().iter().filter(has).take(5).cloned());
    Err(match (like.is_empty(), genes.is_some()) {
        (false, _) => format!(
            "no gene or measurement is called {by:?}. Did you mean {}?",
            like.join(", ")
        ),
        (true, true) => format!(
            "no gene or measurement is called {by:?} (genes.list has the genes of this panel)"
        ),
        (true, false) => {
            format!("no measurement is called {by:?}, and these cells have no gene counts")
        }
    })
}

fn color_by(v: &mut dyn Viewer, args: &Value) -> CommandResult {
    let by = args["by"].as_str().ok_or("by is required")?;
    let number = |k: &str| args[k].as_f64().map(|n| n as f32);
    let d = v.detections_mut().ok_or("no slide open")?;
    if d.is_empty() {
        return Err("there are no cells on this slide".into());
    }
    if by.eq_ignore_ascii_case("class") {
        d.color_by(None, None, None)?;
        return Ok(json!({ "by": "class" }));
    }
    let column = column_of(d, by)?;
    d.color_by(Some(&column), number("min"), number("max"))?;
    let (scale, c) = d.colored_by().ok_or("the measurement is gone")?;
    let values = || {
        (0..d.len())
            .map(|i| d.value(i, c))
            .filter(|v| v.is_finite())
    };
    let mut reply = json!({
        "by": scale.column, "min": scale.min, "max": scale.max,
        "cells": d.len(), "cells_with_a_value": values().count(),
    });
    if is_counts(&column) {
        reply["cells_with_any"] = json!(values().filter(|v| *v > 0.0).count());
        reply["transcripts"] = json!(values().map(f64::from).sum::<f64>());
    }
    // Colours that nobody sees would look like a failure.
    v.set_layer_visible(Layer::Detections, true);
    v.set_layer_visible(Layer::DetectionFill, true);
    Ok(reply)
}

fn list(v: &mut dyn Viewer, args: &Value) -> CommandResult {
    let d = v.detections().ok_or("no slide open")?;
    let g = d
        .genes()
        .ok_or("the cells on this slide have no gene counts")?;
    let limit = args["limit"].as_u64().unwrap_or(50).min(10_000) as usize;
    let part = args["search"].as_str().unwrap_or_default();
    let found = g.search(part, args["controls"] == true, limit);
    let genes = g.features().iter().filter(|f| f.is_gene()).count();
    Ok(json!({
        "genes": genes,
        "controls": g.features().len() - genes,
        "cells": g.len(),
        "found": found.iter().map(|&f| &g.features()[f]).collect::<Vec<_>>(),
    }))
}

pub struct GeneCommands;

impl Extension for GeneCommands {
    fn name(&self) -> &'static str {
        "genes"
    }

    fn register(&self, r: &mut Registry) {
        #[cfg(not(target_arch = "wasm32"))]
        r.add(
            Command::with_args(
                "file.open-xenium",
                "Open Xenium run…",
                Menu::File,
                json!({"type": "object", "properties": {
                    "path": {"type": "string", "description": "The run's output folder, with experiment.xenium in it. Without it, a folder dialog opens."},
                    "again": {"type": "boolean", "description": "Read the cells again, in place of those on the slide"}
                }}),
                |v, args| v.open_xenium(args),
            )
            .describe("Open the output folder of a Xenium run (10x Genomics): its image with a channel for each stain, and on it the cells that the Xenium software outlined, each with its counts of transcripts of every gene. The cells are read in the background (analysis.status); Undo takes them off. Then detections.color-by colours them by a gene."),
        );
        r.add(
            Command::with_args(
                "genes.list",
                "List genes",
                Menu::Analyze,
                json!({"type": "object", "properties": {
                    "search": {"type": "string", "description": "A part of the symbol or accession, such as CD3 or ENSG00000119888"},
                    "controls": {"type": "boolean", "description": "List the control probes and codewords too"},
                    "limit": {"type": "integer", "minimum": 1, "description": "How many at most (default 50)"}
                }}),
                |v, args| list(v, args),
            )
            .needs_slide()
            .hidden()
            .read_only()
            .describe("The genes counted in the slide's cells, most found first: symbol, accession, how many cells have at least one transcript and how many transcripts there are."),
        );
        r.add(
            Command::with_args(
                "detections.color-by",
                "Colour cells by",
                Menu::Analyze,
                json!({"type": "object", "required": ["by"], "properties": {
                    "by": {"type": "string", "description": "A gene's symbol or accession, a measurement's column name, or \"class\" for the class colours again"},
                    "min": {"type": "number", "description": "The value at the dark end of the scale (default: 0 for a gene, else the 0.5th percentile)"},
                    "max": {"type": "number", "description": "The value at the bright end (default: the 99.5th percentile)"}
                }}),
                |v, args| color_by(v, args),
            )
            .needs_slide()
            .hidden()
            .describe("Colour the cells by a gene's transcript count or any other measurement, from dark (little) to bright (much), instead of by class. A gene becomes a measurement column, so plots, gates and exports have it too. Counts are as the instrument gave them, not normalised. The colours are kept with the project; Undo brings the old ones back."),
        );
    }
}

/// The folder of a Xenium run that is being read.
#[cfg(not(target_arch = "wasm32"))]
pub struct Reading {
    pub source: Arc<dyn patina_core::TileSource>,
    pub started: std::time::Instant,
    pub job: crate::loader::Job<Result<patina_analysis::xenium::Cells, String>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn by(column: &str) -> ColorBy {
        let column = column.to_owned();
        ColorBy {
            column,
            min: 0.0,
            max: 7.0,
        }
    }

    #[test]
    fn the_key_says_what_is_counted() {
        assert_eq!(
            title(&by("Gene: EPCAM")),
            "Gene: EPCAM (transcripts per cell)"
        );
        assert_eq!(title(&by("Nucleus: CD8 mean")), "Nucleus: CD8 mean");
        let [_, top] = ends(&by("Gene: EPCAM"));
        assert_eq!(top, "7 or more");
    }
}
