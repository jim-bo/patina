//! Multiplex UI: the background compartment measurement, its dialog, and
//! the gating panel (marker thresholds with a histogram, phenotypes,
//! counts). Every change goes through a `multiplex.*` command, as an agent
//! would make it.

use std::collections::BTreeMap;
use std::sync::Arc;

use egui::{Color32, Stroke};
use patina_api::{Value, json};
use patina_core::multiplex::{Gating, histogram};
use patina_core::{Detections, Progress, TileSource};

use crate::annotate::Edit;
use crate::loader::Job;

// ---- background measurement ----

/// Column names, and each object's index with its values (the same as
/// `patina_analysis::compartments::Measured`).
pub type Measured = (Vec<String>, Vec<(usize, Vec<f32>)>);

const COMPARTMENTS: [&str; 4] = ["Nucleus", "Cytoplasm", "Membrane", "Cell"];
const STATS: [&str; 6] = ["mean", "median", "std", "min", "max", "total"];

/// A compartment measurement running on a worker thread.
pub struct MeasureRun {
    pub progress: Arc<Progress>,
    pub job: Job<Result<Measured, String>>,
    /// Detection ids by object index, so results land on the right cells
    /// even if detections changed meanwhile.
    pub ids: Vec<u64>,
    pub source: Arc<dyn TileSource>,
    pub started: std::time::Instant,
}

impl MeasureRun {
    /// Measuring reads slide pixels with `patina-analysis`, which the
    /// browser build does not have.
    #[cfg(target_arch = "wasm32")]
    pub fn start(
        _ctx: &egui::Context,
        _source: Arc<dyn TileSource>,
        _names: Vec<String>,
        _dets: &Detections,
        _args: &Value,
    ) -> Result<Self, String> {
        Err("measuring is not available in the browser".into())
    }

    /// Parse `multiplex.measure` arguments and start.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn start(
        ctx: &egui::Context,
        source: Arc<dyn TileSource>,
        names: Vec<String>,
        dets: &Detections,
        args: &Value,
    ) -> Result<Self, String> {
        use patina_analysis::compartments::{Compartment, MeasureParams, Stat};
        if dets.is_empty() {
            return Err("no detections to measure: run Analyze > Cell detection first".into());
        }
        let mut p = MeasureParams::default();
        if let Some(a) = args["compartments"].as_array() {
            p.compartments = a
                .iter()
                .map(|x| Compartment::parse(x.as_str().unwrap_or("")))
                .collect::<Result<_, _>>()?;
        }
        if let Some(a) = args["stats"].as_array() {
            p.stats = a
                .iter()
                .map(|x| Stat::parse(x.as_str().unwrap_or("")))
                .collect::<Result<_, _>>()?;
        }
        if let Some(a) = args["channels"].as_array() {
            let list: Vec<usize> = a
                .iter()
                .map(|c| {
                    match c {
                        Value::Number(n) => n.as_u64().map(|n| n as usize),
                        Value::String(s) => names.iter().position(|n| n == s),
                        _ => None,
                    }
                    .ok_or_else(|| format!("no channel {c}; channels: {names:?}"))
                })
                .collect::<Result<_, _>>()?;
            if !list.is_empty() {
                p.channels = Some(list);
            }
        }
        if let Some(v) = args["pixel_size_um"].as_f64() {
            p.pixel_size_um = Some(v);
        }
        if let Some(v) = args["membrane_um"].as_f64() {
            if v.is_nan() || v <= 0.0 {
                return Err("membrane_um must be positive".into());
            }
            p.membrane_um = v;
        }
        let objects: Vec<patina_analysis::compartments::Object> = dets
            .items()
            .iter()
            .enumerate()
            .map(|(i, d)| (i, d.nucleus.clone(), d.cell.clone()))
            .collect();
        let ids = dets.items().iter().map(|d| d.id).collect();
        let progress = Arc::new(Progress::new());
        let (pr, src) = (progress.clone(), source.clone());
        let job = Job::spawn(ctx, move || {
            patina_analysis::compartments::measure(src.as_ref(), &names, &objects, &p, &pr)
        });
        Ok(Self {
            progress,
            job,
            ids,
            source,
            started: std::time::Instant::now(),
        })
    }

    pub fn status(&self) -> Value {
        let (done, total) = self.progress.counts();
        json!({
            "state": if self.progress.cancelled() { "cancelling" } else { "running" },
            "task": "measure",
            "blocks_done": done,
            "blocks": total,
            "fraction": self.progress.fraction(),
            "message": self.progress.message(),
            "seconds": self.started.elapsed().as_secs_f64(),
        })
    }

    /// Put the results into `dets` and re-apply the gating. Returns how
    /// many cells got values and the number of columns.
    pub fn finish(ids: &[u64], dets: &mut Detections, out: Measured) -> (usize, usize) {
        let (columns, rows) = out;
        let index: std::collections::HashMap<u64, usize> = dets
            .items()
            .iter()
            .enumerate()
            .map(|(i, d)| (d.id, i))
            .collect();
        let rows: Vec<(usize, Vec<f32>)> = rows
            .into_iter()
            .filter_map(|(k, v)| Some((*index.get(ids.get(k)?)?, v)))
            .collect();
        let n = rows.len();
        dets.set_values(&columns, &rows);
        if let Some(g) = dets.gating.clone()
            && !g.markers.is_empty()
            && let Err(e) = g.apply(dets)
        {
            log::warn!("gating not re-applied after measuring: {e}");
        }
        (n, columns.len())
    }
}

// ---- measure dialog ----

#[derive(Debug, Clone)]
pub struct MeasureDraft {
    pub compartments: [bool; 4],
    pub stats: [bool; 6],
    pub full_resolution: bool,
    pub pixel_size_um: f64,
    pub membrane_um: f64,
}

impl Default for MeasureDraft {
    fn default() -> Self {
        Self {
            compartments: [true; 4],
            stats: [true, false, false, false, false, false],
            full_resolution: true,
            pixel_size_um: 0.5,
            membrane_um: 1.0,
        }
    }
}

pub fn measure_dialog(
    ctx: &egui::Context,
    mut d: MeasureDraft,
    cells: usize,
    channels: usize,
) -> (Option<MeasureDraft>, Option<Edit>) {
    let mut open = true;
    let mut run = None;
    let mut cancel = false;
    egui::Window::new("Measure cell compartments")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_width(360.0)
        .show(ctx, |ui| {
            ui.label(format!(
                "Measures {channels} channels in each of {cells} cells. Columns with the same \
                 name are replaced."
            ));
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label("Compartments:");
                for (k, c) in COMPARTMENTS.iter().enumerate() {
                    ui.checkbox(&mut d.compartments[k], *c);
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Statistics:");
                for (k, s) in STATS.iter().enumerate() {
                    ui.checkbox(&mut d.stats[k], *s);
                }
            });
            ui.checkbox(&mut d.full_resolution, "Full resolution");
            if !d.full_resolution {
                ui.horizontal(|ui| {
                    let l = ui.label("Pixel size (µm)");
                    ui.add(
                        egui::DragValue::new(&mut d.pixel_size_um)
                            .range(0.1..=10.0)
                            .speed(0.01),
                    )
                    .labelled_by(l.id);
                });
            }
            ui.horizontal(|ui| {
                let l = ui.label("Membrane thickness (µm)");
                ui.add(
                    egui::DragValue::new(&mut d.membrane_um)
                        .range(0.1..=10.0)
                        .speed(0.05),
                )
                .labelled_by(l.id);
            });
            let columns = channels
                * d.compartments.iter().filter(|x| **x).count()
                * d.stats.iter().filter(|x| **x).count();
            ui.weak(format!(
                "{columns} columns, about {} MB for these cells",
                (columns * cells * 4) / 1_000_000
            ));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let ok = columns > 0 && cells > 0;
                if ui.add_enabled(ok, egui::Button::new("Measure")).clicked() {
                    let comps: Vec<&str> = COMPARTMENTS
                        .iter()
                        .zip(d.compartments)
                        .filter(|(_, on)| *on)
                        .map(|(c, _)| *c)
                        .collect();
                    let stats: Vec<&str> = STATS
                        .iter()
                        .zip(d.stats)
                        .filter(|(_, on)| *on)
                        .map(|(s, _)| *s)
                        .collect();
                    let mut args = json!({
                        "compartments": comps,
                        "stats": stats,
                        "membrane_um": d.membrane_um,
                    });
                    if !d.full_resolution {
                        args["pixel_size_um"] = json!(d.pixel_size_um);
                    }
                    run = Some(("multiplex.measure", args));
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
        });
    if run.is_some() || !open || cancel {
        (None, run)
    } else {
        (Some(d), None)
    }
}

// ---- gating panel ----

/// The gating panel's own state.
#[derive(Default)]
pub struct GatingUi {
    /// The marker whose histogram shows.
    pub selected: Option<String>,
    pub show_all: bool,
    pub filter: String,
    /// Phenotype being edited: name, parent, marker → +1 / -1.
    pub edit: Option<PhenotypeDraft>,
    hist: Option<Hist>,
}

/// A cached histogram: measurement, detections generation, edges, counts.
type Hist = (String, u64, (Vec<f64>, Vec<u32>));

#[derive(Debug, Clone, Default)]
pub struct PhenotypeDraft {
    /// The name it had, for renames; empty for a new one.
    pub original: String,
    pub name: String,
    pub parent: String,
    pub rule: BTreeMap<String, i8>,
}

fn rule_text(p: &patina_core::multiplex::Phenotype) -> String {
    let mut parts: Vec<String> = p.positive.iter().map(|m| format!("{m}+")).collect();
    parts.extend(p.negative.iter().map(|m| format!("{m}−")));
    if parts.is_empty() {
        "any".into()
    } else {
        parts.join(" ")
    }
}

/// The panel. `channels` are the slide's channel names.
pub fn panel(
    ui: &mut egui::Ui,
    dets: &Detections,
    channels: &[String],
    st: &mut GatingUi,
    measuring: Option<f32>,
) -> Vec<Edit> {
    let mut edits: Vec<Edit> = Vec::new();
    let g: Gating = dets.gating.clone().unwrap_or_default();
    let cols = dets.columns();
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("Measure compartments…")
            .on_hover_text("Nucleus, cytoplasm, membrane and cell intensity of every channel")
            .clicked()
        {
            edits.push(("multiplex.measure-dialog", json!({})));
        }
        if ui
            .button("Channel names…")
            .on_hover_text("Load an MCMICRO markers.csv or a list of names")
            .clicked()
        {
            edits.push(("multiplex.load-markers", json!({})));
        }
    });
    if let Some(f) = measuring {
        ui.add(egui::ProgressBar::new(f).text("Measuring…"));
    }
    if dets.is_empty() {
        ui.weak("No cells yet. Detect cells first (Analyze > Cell detection).");
        return edits;
    }
    let positivity = g.positivity(dets).ok();

    // ---- markers ----
    ui.separator();
    ui.horizontal(|ui| {
        ui.strong("Markers");
        ui.checkbox(&mut st.show_all, "All channels")
            .on_hover_text("Also list nuclear and background channels");
    });
    ui.add(egui::TextEdit::singleline(&mut st.filter).hint_text("Filter markers"));
    let filter = st.filter.to_ascii_lowercase();
    egui::Grid::new("gates").num_columns(5).striped(true).show(ui, |ui| {
        for name in channels {
            let label = patina_core::markers::parse_name(name);
            let gate = g.markers.iter().position(|m| &m.marker == name);
            if gate.is_none() && !st.show_all && (label.nuclear || label.background) {
                continue;
            }
            if !filter.is_empty() && !name.to_ascii_lowercase().contains(&filter) {
                continue;
            }
            let mut on = gate.is_some();
            let has_values = crate::multiplex::default_measurement(cols, name).is_some();
            let r = ui.add_enabled(has_values, egui::Checkbox::without_text(&mut on));
            let r = r.on_hover_text("Gate this marker");
            let r = if has_values { r } else { r.on_disabled_hover_text("No measurement for this channel yet") };
            if r.changed() {
                if on {
                    edits.push(("multiplex.set-gate", json!({"marker": name, "auto": "otsu-log"})));
                    st.selected = Some(name.clone());
                } else {
                    edits.push(("multiplex.remove-gate", json!({"marker": name})));
                }
            }
            let text = match label.cycle {
                Some(c) => format!("{name}  ·c{c}"),
                None => name.clone(),
            };
            if ui
                .selectable_label(st.selected.as_deref() == Some(name.as_str()), text)
                .clicked()
            {
                st.selected = Some(name.clone());
            }
            match gate {
                Some(k) => {
                    let m = &g.markers[k];
                    let mut t = m.threshold;
                    let speed = (t.abs() * 0.01).max(0.01);
                    let r = ui.add(egui::DragValue::new(&mut t).speed(speed));
                    if r.changed() {
                        edits.push(("multiplex.set-gate", json!({"marker": name, "threshold": t})));
                        st.selected = Some(name.clone());
                    }
                    if let Some((pos, known)) = positivity.as_ref().map(|p| p.count(k)) {
                        let pct = if known > 0 { 100.0 * pos as f64 / known as f64 } else { 0.0 };
                        ui.label(format!("{pct:.1}%")).on_hover_text(format!("{pos} of {known} cells positive"));
                    } else {
                        ui.label("–");
                    }
                    ui.menu_button("…", |ui| {
                        for (label, auto) in [("Otsu", "otsu"), ("Otsu (log)", "otsu-log"), ("95th percentile", "percentile:95")] {
                            if ui.button(label).clicked() {
                                edits.push(("multiplex.set-gate", json!({"marker": name, "auto": auto})));
                                ui.close();
                            }
                        }
                        ui.separator();
                        let needle = format!(": {name} ");
                        for c in cols.iter().filter(|c| c.contains(&needle)) {
                            if ui.selectable_label(*c == m.measurement, c).clicked() {
                                edits.push(("multiplex.set-gate", json!({"marker": name, "measurement": c, "auto": "otsu-log"})));
                                ui.close();
                            }
                        }
                    });
                }
                None => {
                    ui.label("");
                    ui.label("");
                    ui.label("");
                }
            }
            ui.end_row();
        }
    });

    // Histogram of the selected marker, with its threshold; click or drag
    // to move the threshold.
    if st.selected.is_none() {
        st.selected = g.markers.first().map(|m| m.marker.clone());
    }
    if let Some(name) = st.selected.clone()
        && let Some(m) = g
            .markers
            .iter()
            .find(|m| m.marker == name)
            .map(|m| m.measurement.clone())
            .or_else(|| crate::multiplex::default_measurement(cols, &name))
        && let Some(c) = dets.column_index(&m)
    {
        let key = (m.clone(), dets.generation());
        if st
            .hist
            .as_ref()
            .is_none_or(|(k, gen_, _)| (k, *gen_) != (&key.0, key.1))
        {
            let vals: Vec<f32> = (0..dets.len()).map(|i| dets.value(i, c)).collect();
            st.hist = Some((key.0.clone(), key.1, histogram(&vals, 80, true)));
        }
        let (edges, counts) = &st.hist.as_ref().expect("set above").2;
        ui.add_space(4.0);
        ui.weak(&m);
        let threshold = g
            .markers
            .iter()
            .find(|x| x.marker == name)
            .map(|x| x.threshold);
        if let Some(t) = hist_plot(ui, edges, counts, threshold) {
            edits.push((
                "multiplex.set-gate",
                json!({"marker": name, "measurement": m, "threshold": t}),
            ));
        }
    }

    // ---- phenotypes ----
    ui.separator();
    ui.horizontal(|ui| {
        ui.strong("Phenotypes");
        if ui
            .add_enabled(!g.markers.is_empty(), egui::Button::new("Add"))
            .clicked()
        {
            st.edit = Some(PhenotypeDraft::default());
        }
    });
    let counts = dets.class_counts();
    if g.phenotypes.is_empty() {
        ui.weak("Without phenotypes, cells are classed by their positive markers (CD3: CD8).");
    }
    // Hierarchy order: roots, then each one's children, indented.
    fn walk<'a>(
        g: &'a Gating,
        parent: Option<&str>,
        depth: usize,
        out: &mut Vec<(usize, &'a patina_core::multiplex::Phenotype)>,
    ) {
        for p in g
            .phenotypes
            .iter()
            .filter(|p| p.parent.as_deref() == parent)
        {
            out.push((depth, p));
            if depth < 8 {
                walk(g, Some(&p.name), depth + 1, out);
            }
        }
    }
    let mut ordered = Vec::new();
    walk(&g, None, 0, &mut ordered);
    egui::Grid::new("phenotypes")
        .num_columns(4)
        .striped(true)
        .show(ui, |ui| {
            for (depth, p) in &ordered {
                let c = p.color.unwrap_or([200, 200, 200]);
                ui.horizontal(|ui| {
                    ui.add_space(*depth as f32 * 12.0);
                    let (r, painter) =
                        ui.allocate_painter(egui::vec2(12.0, 12.0), egui::Sense::hover());
                    painter.rect_filled(r.rect, 2.0, Color32::from_rgb(c[0], c[1], c[2]));
                    ui.label(&p.name);
                });
                ui.weak(rule_text(p));
                ui.label(counts.get(&p.name).copied().unwrap_or(0).to_string());
                ui.horizontal(|ui| {
                    if ui.small_button("Edit").clicked() {
                        let mut rule = BTreeMap::new();
                        for m in &p.positive {
                            rule.insert(m.clone(), 1);
                        }
                        for m in &p.negative {
                            rule.insert(m.clone(), -1);
                        }
                        st.edit = Some(PhenotypeDraft {
                            original: p.name.clone(),
                            name: p.name.clone(),
                            parent: p.parent.clone().unwrap_or_default(),
                            rule,
                        });
                    }
                    if ui.small_button("×").on_hover_text("Remove").clicked() {
                        edits.push(("multiplex.remove-phenotype", json!({"name": p.name})));
                    }
                });
                ui.end_row();
            }
            if !g.phenotypes.is_empty() {
                ui.weak(g.fallback());
                ui.weak("none fits");
                ui.label(counts.get(g.fallback()).copied().unwrap_or(0).to_string());
                ui.label("");
                ui.end_row();
            }
        });
    if let Some(d) = &mut st.edit {
        let mut done = false;
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.horizontal(|ui| {
                let l = ui.label("Name");
                ui.text_edit_singleline(&mut d.name).labelled_by(l.id);
            });
            ui.horizontal(|ui| {
                let l = ui.label("Within");
                egui::ComboBox::from_id_salt("pheno-parent")
                    .selected_text(if d.parent.is_empty() { "(all cells)" } else { d.parent.as_str() })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut d.parent, String::new(), "(all cells)");
                        for p in &g.phenotypes {
                            if p.name != d.original {
                                ui.selectable_value(&mut d.parent, p.name.clone(), &p.name);
                            }
                        }
                    })
                    .response
                    .labelled_by(l.id);
            });
            ui.weak("Click a marker: + positive, − negative, blank either.");
            ui.horizontal_wrapped(|ui| {
                for m in &g.markers {
                    let v = d.rule.get(&m.marker).copied().unwrap_or(0);
                    let text = match v {
                        1 => format!("{}+", m.marker),
                        -1 => format!("{}−", m.marker),
                        _ => m.marker.clone(),
                    };
                    if ui.selectable_label(v != 0, text).clicked() {
                        let next = match v {
                            0 => 1,
                            1 => -1,
                            _ => 0,
                        };
                        if next == 0 {
                            d.rule.remove(&m.marker);
                        } else {
                            d.rule.insert(m.marker.clone(), next);
                        }
                    }
                }
            });
            ui.horizontal(|ui| {
                let ok = !d.name.trim().is_empty();
                if ui.add_enabled(ok, egui::Button::new("Save")).clicked() {
                    let pos: Vec<&String> = d.rule.iter().filter(|(_, v)| **v > 0).map(|(k, _)| k).collect();
                    let neg: Vec<&String> = d.rule.iter().filter(|(_, v)| **v < 0).map(|(k, _)| k).collect();
                    let mut args = json!({
                        "name": if d.original.is_empty() { d.name.trim() } else { d.original.as_str() },
                        "positive": pos,
                        "negative": neg,
                        "parent": if d.parent.is_empty() { Value::Null } else { json!(d.parent) },
                    });
                    if !d.original.is_empty() && d.original != d.name.trim() {
                        args["rename"] = json!(d.name.trim());
                    }
                    edits.push(("multiplex.set-phenotype", args));
                    done = true;
                }
                if ui.button("Cancel").clicked() {
                    done = true;
                }
            });
        });
        if done {
            st.edit = None;
        }
    }

    // ---- files ----
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        if ui.button("Export positivity…").clicked() {
            edits.push(("multiplex.export-positivity", json!({})));
        }
        if ui.button("Export counts…").clicked() {
            edits.push(("multiplex.export-counts", json!({})));
        }
        if ui.button("Save gating…").clicked() {
            edits.push(("multiplex.save-gating", json!({})));
        }
        if ui.button("Load gating…").clicked() {
            edits.push(("multiplex.load-gating", json!({})));
        }
    });
    if !g.overrides.is_empty() {
        ui.weak(format!(
            "{} cell calls overridden by hand",
            g.overrides.len()
        ));
    }
    edits
}

/// A histogram with a threshold line. Returns a new threshold when the
/// user clicks or drags on it.
fn hist_plot(
    ui: &mut egui::Ui,
    edges: &[f64],
    counts: &[u32],
    threshold: Option<f32>,
) -> Option<f32> {
    let w = ui.available_width().max(120.0);
    let (resp, painter) = ui.allocate_painter(egui::vec2(w, 80.0), egui::Sense::click_and_drag());
    let r = resp.rect;
    painter.rect_filled(r, 2.0, ui.visuals().extreme_bg_color);
    let max = counts.iter().copied().max().unwrap_or(1).max(1) as f32;
    let n = counts.len().max(1) as f32;
    // Bins are equal on ln(1 + v), so position maps through the same curve.
    let lo = edges.first().copied().unwrap_or(0.0).max(0.0).ln_1p();
    let hi = edges.last().copied().unwrap_or(1.0).max(0.0).ln_1p();
    let span = (hi - lo).max(1e-9);
    let x_of =
        |v: f64| r.min.x + (((v.max(0.0).ln_1p() - lo) / span) as f32).clamp(0.0, 1.0) * r.width();
    let v_of = |x: f32| (lo + f64::from((x - r.min.x) / r.width()).clamp(0.0, 1.0) * span).exp_m1();
    let fill = ui
        .visuals()
        .widgets
        .inactive
        .fg_stroke
        .color
        .gamma_multiply(0.7);
    for (i, &c) in counts.iter().enumerate() {
        let x0 = r.min.x + i as f32 / n * r.width();
        let x1 = r.min.x + (i + 1) as f32 / n * r.width();
        // Square root so small populations stay visible.
        let h = (c as f32 / max).sqrt() * (r.height() - 4.0);
        painter.rect_filled(
            egui::Rect::from_min_max(egui::pos2(x0, r.max.y - h), egui::pos2(x1, r.max.y)),
            0.0,
            fill,
        );
    }
    if let Some(t) = threshold {
        let x = x_of(f64::from(t));
        painter.line_segment(
            [egui::pos2(x, r.min.y), egui::pos2(x, r.max.y)],
            Stroke::new(2.0, Color32::from_rgb(255, 80, 80)),
        );
        painter.text(
            egui::pos2(x + 3.0, r.min.y + 2.0),
            egui::Align2::LEFT_TOP,
            format!("{t:.4}"),
            egui::FontId::proportional(11.0),
            Color32::from_rgb(255, 120, 120),
        );
    }
    let resp = resp.on_hover_text("Click or drag to set the threshold (log scale)");
    if (resp.clicked() || resp.dragged())
        && let Some(p) = resp.interact_pointer_pos()
    {
        return Some(v_of(p.x) as f32);
    }
    None
}
