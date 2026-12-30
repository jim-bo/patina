//! The Explore panel and its slide overlays: the cell selection,
//! populations, linked plots (histogram, scatter, heatmap), embeddings and
//! density maps.
//!
//! Plots read the detections and the shared cell selection and draw the
//! selected cells in the same yellow as the slide. Every brush (a range on
//! a histogram, a lasso on a scatter, a click on a heatmap row) becomes a
//! `selection.set` command with a query, as an agent would send it, so the
//! selection, the slide and the table follow at once.

use std::collections::HashMap;

use egui::{Color32, Pos2, Rect, Sense, Stroke, Vec2};
use patina_api::{Value, json};
use patina_core::Detections;
use patina_core::annotation::PathClass;
use patina_core::explore::{
    CellSet, DensityLayer, DensityMeasure, ExploreState, Histogram, PlotKind, PlotSpec, bin2d,
    class_means, histogram, robust_range,
};

use crate::analysis::{SELECTED, shown_name};
use crate::annotate::Edit;
use crate::theme::tokens;

/// Scatter plots draw every cell up to this many; above it they draw
/// binned density, but brushing still tests every cell.
const MAX_POINTS: usize = 30_000;
const HIST_BINS: usize = 60;

/// What the panel remembers between frames.
#[derive(Default)]
pub struct ExploreUi {
    pub pop_name: String,
    /// 0 UMAP, 1 PCA.
    pub method: usize,
    /// Density map inputs: "" for all cells, "class:X" or "pop:X".
    pub density_cells: String,
    pub density_positive: String,
    pub density_percent: bool,
    pub density_radius: f64,
    /// Summary scope: 0 slide, 1 view, 2 selection.
    pub stats_scope: usize,
    brush: Option<Brush>,
    cache: HashMap<u32, (CacheKey, PlotData)>,
    textures: HashMap<u32, (u64, egui::TextureHandle)>,
}

struct Brush {
    plot: u32,
    points: Vec<Pos2>,
}

type CacheKey = (u64, u64, u64, u32);

enum PlotData {
    Hist(Histogram),
    Scatter(Scatter),
    Heat(Value),
    Empty(String),
}

struct Scatter {
    xr: (f64, f64),
    yr: (f64, f64),
    /// Points (x, y, row) when there are few enough to draw each.
    points: Option<Vec<(f32, f32, u32)>>,
    /// Binned counts of all cells and of the selected ones.
    bins: Option<(usize, usize, Vec<u32>, Vec<u32>)>,
    n: usize,
}

fn op_for(m: egui::Modifiers) -> &'static str {
    if m.alt {
        "remove"
    } else if m.shift {
        "add"
    } else if m.command {
        "intersect"
    } else {
        "set"
    }
}

pub fn fmt_num(v: f64) -> String {
    if !v.is_finite() {
        return "–".into();
    }
    let a = v.abs();
    if a >= 1e4 || (a > 0.0 && a < 1e-3) {
        format!("{v:.2e}")
    } else if a >= 100.0 {
        format!("{v:.0}")
    } else if a >= 1.0 {
        format!("{v:.2}")
    } else {
        format!("{v:.3}")
    }
}

/// The Explore panel. Returns commands to run.
#[allow(clippy::too_many_arguments)]
pub fn panel(
    ui: &mut egui::Ui,
    d: &Detections,
    ex: &ExploreState,
    classes: &[PathClass],
    st: &mut ExploreUi,
    view_rect: Option<[f64; 4]>,
) -> Vec<Edit> {
    let mut edits = Vec::new();
    if st.density_radius <= 0.0 {
        st.density_radius = 50.0;
    }
    if d.is_empty() {
        ui.weak(
            "No detections yet. Run Analyze > Detect cells, then measure, to explore the cells \
             here.",
        );
        return edits;
    }
    let sel = d.cell_selection();
    // ---- selection ----
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new(format!("{}", sel.count()))
                .strong()
                .color(SELECTED),
        );
        ui.label(format!("of {} cells selected", d.len()));
    });
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(!sel.is_empty(), egui::Button::new("Clear selection"))
            .on_hover_text("Select no cells. The cells stay.")
            .clicked()
        {
            edits.push(("selection.clear", json!({})));
        }
        if ui.button("Invert").clicked() {
            edits.push(("selection.invert", json!({})));
        }
        if ui
            .add_enabled(!sel.is_empty(), egui::Button::new("Go to"))
            .on_hover_text("Centre the view on the selected cells")
            .clicked()
        {
            edits.push((
                "selection.set",
                json!({"scope": "selection", "center": true}),
            ));
        }
        if ui
            .button("In annotation")
            .on_hover_text("Select the cells inside the selected area annotations")
            .clicked()
        {
            edits.push((
                "selection.set",
                json!({"scope": "annotation", "op": op_for(ui.input(|i| i.modifiers))}),
            ));
        }
    });
    ui.weak("Brush in a plot or use selection mode (S) on the slide. Shift adds, Alt removes.");
    ui.add_space(4.0);

    // ---- populations ----
    egui::CollapsingHeader::new(format!("Populations ({})", d.explore.populations.len()))
        .id_salt("explore-populations")
        .default_open(true)
        .show(ui, |ui| {
            for p in &d.explore.populations {
                ui.horizontal(|ui| {
                    let (r, painter) = ui.allocate_painter(Vec2::splat(12.0), Sense::hover());
                    painter.rect_filled(
                        r.rect.shrink(1.0),
                        2.0,
                        Color32::from_rgb(p.color[0], p.color[1], p.color[2]),
                    );
                    ui.label(&p.name).on_hover_text(
                        p.query
                            .as_ref()
                            .map_or_else(|| "Saved selection".to_owned(), |q| q.describe()),
                    );
                    ui.weak(format!("{}", p.ids.len()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .small_button("×")
                            .on_hover_text("Delete population")
                            .accessible_name(format!("Delete population {}", p.name))
                            .clicked()
                        {
                            edits.push(("population.delete", json!({"name": p.name})));
                        }
                        if ui
                            .small_button("Classify")
                            .on_hover_text("Set these cells' class to the population's name")
                            .clicked()
                        {
                            edits.push(("population.apply-class", json!({"name": p.name})));
                        }
                        if ui.small_button("Select").clicked() {
                            let op = op_for(ui.input(|i| i.modifiers));
                            edits.push(("selection.set", json!({"population": p.name, "op": op})));
                        }
                    });
                });
            }
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut st.pop_name)
                        .hint_text("Name")
                        .desired_width(140.0),
                )
                .accessible_name("Population name");
                let ok = !st.pop_name.trim().is_empty() && !sel.is_empty();
                if ui
                    .add_enabled(ok, egui::Button::new("Save selection"))
                    .on_hover_text("Save the selected cells as a population")
                    .clicked()
                {
                    edits.push(("population.save", json!({"name": st.pop_name.trim()})));
                    st.pop_name.clear();
                }
            });
        });

    // ---- summary ----
    egui::CollapsingHeader::new("Summary")
        .id_salt("explore-summary")
        .default_open(false)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                for (k, name) in ["Slide", "View", "Selection"].into_iter().enumerate() {
                    ui.selectable_value(&mut st.stats_scope, k, name);
                }
            });
            let scope = match st.stats_scope {
                1 => match view_rect {
                    Some(r) => CellSet::from_indices(
                        d.len(),
                        d.in_rect([r[0] as f32, r[1] as f32, r[2] as f32, r[3] as f32])
                            .into_iter()
                            .filter(|&i| {
                                let c = d.centroid(i);
                                f64::from(c[0]) >= r[0]
                                    && f64::from(c[0]) <= r[2]
                                    && f64::from(c[1]) >= r[1]
                                    && f64::from(c[1]) <= r[3]
                            }),
                    ),
                    None => CellSet::new(d.len()),
                },
                2 => sel.clone(),
                _ => CellSet::full(d.len()),
            };
            let counts = patina_core::explore::class_counts(d, &scope);
            ui.label(format!("{} cells", scope.count()));
            egui::Grid::new("explore-class-counts")
                .num_columns(3)
                .striped(true)
                .show(ui, |ui| {
                    for (c, n) in &counts {
                        let name = if c.is_empty() { "Unclassified" } else { c };
                        ui.label(name);
                        ui.label(n.to_string());
                        ui.weak(format!(
                            "{:.1}%",
                            100.0 * *n as f64 / scope.count().max(1) as f64
                        ));
                        ui.end_row();
                    }
                });
        });

    // ---- plots ----
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.strong("Plots");
        for (label, kind) in [
            ("+ Histogram", "histogram"),
            ("+ Scatter", "scatter"),
            ("+ Heatmap", "heatmap"),
        ] {
            if ui.small_button(label).clicked() {
                edits.push(("stats.open-plot", json!({"kind": kind})));
            }
        }
    });
    let cols = d.columns();
    let key_base = (d.generation(), d.cell_selection_rev(), ex.generation);
    // A plot just asked for scrolls into view; those already there when the
    // panel opens don't.
    let (seen, frame) = (
        egui::Id::unique("explore-drawn"),
        ui.ctx().cumulative_frame_nr(),
    );
    let open = ui.data(|d| d.get_temp::<u64>(seen)) == Some(frame.wrapping_sub(1));
    ui.data_mut(|d| d.insert_temp(seen, frame));
    for p in &ex.plots {
        ui.add_space(2.0);
        let new = open && !st.cache.contains_key(&p.id);
        let group = egui::Frame::group(ui.style())
            .fill(tokens::BG_SUNKEN)
            .show(ui, |ui| {
                plot_header(ui, p, cols, &mut edits);
                let width = ui.available_width().max(120.0);
                let key = (key_base.0, key_base.1, key_base.2, width as u32);
                let fresh = st.cache.get(&p.id).is_some_and(|(k, _)| *k == key);
                if !fresh {
                    st.cache.insert(p.id, (key, compute(d, p)));
                }
                let data = &st.cache[&p.id].1;
                match data {
                    PlotData::Hist(h) => hist_plot(ui, p, h, &mut st.brush, &mut edits),
                    PlotData::Scatter(s) => {
                        scatter_plot(ui, p, s, d, classes, &mut st.brush, &mut edits);
                    }
                    PlotData::Heat(v) => heatmap(ui, v, &mut edits),
                    PlotData::Empty(why) => {
                        ui.weak(why);
                    }
                }
            });
        if new {
            group.response.scroll_to_me(None);
        }
    }
    st.cache
        .retain(|id, _| ex.plots.iter().any(|p| p.id == *id));

    // ---- embedding ----
    ui.add_space(4.0);
    egui::CollapsingHeader::new("Embedding")
        .id_salt("explore-embedding")
        .default_open(ex.plots.is_empty())
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut st.method, 0, "UMAP");
                ui.selectable_value(&mut st.method, 1, "PCA");
                let inputs = crate::explore::default_inputs(d);
                if ui
                    .button("Compute")
                    .on_hover_text(format!(
                        "From {} standardised measurements; saved as measurement columns",
                        inputs.len()
                    ))
                    .clicked()
                {
                    let method = if st.method == 0 { "umap" } else { "pca" };
                    edits.push(("embedding.compute", json!({"method": method})));
                }
            });
            for e in &d.explore.embeddings {
                ui.weak(format!(
                    "{}: {} from {} measurements",
                    e.columns.join(", "),
                    e.method.to_uppercase(),
                    e.inputs.len()
                ));
            }
        });

    // ---- density maps ----
    egui::CollapsingHeader::new(format!("Density maps ({})", ex.densities.len()))
        .id_salt("explore-density")
        .default_open(false)
        .show(ui, |ui| {
            density_controls(ui, d, ex, st, &mut edits);
        });
    edits
}

fn plot_header(ui: &mut egui::Ui, p: &PlotSpec, cols: &[String], edits: &mut Vec<Edit>) {
    ui.horizontal(|ui| {
        let pick = |ui: &mut egui::Ui,
                    salt: String,
                    cur: Option<&String>,
                    key: &str,
                    edits: &mut Vec<Edit>| {
            egui::ComboBox::from_id_salt(salt)
                .width(130.0)
                .selected_text(cur.map_or("–".into(), |c| shown_name(c)))
                .show_ui(ui, |ui| {
                    for c in cols {
                        if ui.selectable_label(cur == Some(c), shown_name(c)).clicked() {
                            edits.push(("stats.set-plot", json!({"id": p.id, key: c})));
                        }
                    }
                })
                .response
                .accessible_name(format!("Plot {key}"));
        };
        match p.kind {
            PlotKind::Histogram => pick(ui, format!("plot-x-{}", p.id), p.x.as_ref(), "x", edits),
            PlotKind::Scatter => {
                pick(ui, format!("plot-x-{}", p.id), p.x.as_ref(), "x", edits);
                ui.weak("×");
                pick(ui, format!("plot-y-{}", p.id), p.y.as_ref(), "y", edits);
            }
            PlotKind::Heatmap => {
                ui.label("Class means (z-score)");
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("×")
                .on_hover_text("Close plot")
                .accessible_name("Close plot")
                .clicked()
            {
                edits.push(("stats.close-plot", json!({"id": p.id})));
            }
            if p.kind != PlotKind::Heatmap {
                let mut log = p.log;
                if ui.toggle_value(&mut log, "log").changed() {
                    edits.push(("stats.set-plot", json!({"id": p.id, "log": log})));
                }
            }
        });
    });
}

fn compute(d: &Detections, p: &PlotSpec) -> PlotData {
    let all = CellSet::full(d.len());
    let sel = d.cell_selection();
    let col = |n: &Option<String>| n.as_deref().and_then(|n| d.column_index(n));
    match p.kind {
        PlotKind::Histogram => match col(&p.x) {
            Some(c) => PlotData::Hist(histogram(d, &all, Some(sel), c, HIST_BINS, None)),
            None => PlotData::Empty("Pick a measurement.".into()),
        },
        PlotKind::Scatter => match (col(&p.x), col(&p.y)) {
            (Some(x), Some(y)) => {
                let xr = robust_range(d, &all, x);
                let yr = robust_range(d, &all, y);
                // A little margin so edge points are not on the frame.
                let pad = |r: (f64, f64)| {
                    let m = (r.1 - r.0) * 0.03;
                    (r.0 - m, r.1 + m)
                };
                let (xr, yr) = (pad(xr), pad(yr));
                let n = d.len();
                if n <= MAX_POINTS {
                    let pts = (0..n)
                        .filter_map(|i| {
                            let (vx, vy) = (d.value(i, x), d.value(i, y));
                            (vx.is_finite() && vy.is_finite()).then_some((vx, vy, i as u32))
                        })
                        .collect();
                    PlotData::Scatter(Scatter {
                        xr,
                        yr,
                        points: Some(pts),
                        bins: None,
                        n,
                    })
                } else {
                    let (w, h) = (220, 150);
                    let (a, s) = bin2d(d, &all, Some(sel), x, y, xr, yr, w, h);
                    PlotData::Scatter(Scatter {
                        xr,
                        yr,
                        points: None,
                        bins: Some((w, h, a, s)),
                        n,
                    })
                }
            }
            _ => PlotData::Empty("Pick two measurements.".into()),
        },
        PlotKind::Heatmap => {
            let cols: Vec<usize> = if p.columns.is_empty() {
                crate::explore::default_inputs(d)
            } else {
                p.columns.iter().filter_map(|c| d.column_index(c)).collect()
            };
            let cols: Vec<usize> = cols.into_iter().take(40).collect();
            if cols.is_empty() {
                return PlotData::Empty("No measurements to show.".into());
            }
            PlotData::Heat(class_means(d, &all, &cols))
        }
    }
}

fn hist_plot(
    ui: &mut egui::Ui,
    p: &PlotSpec,
    h: &Histogram,
    brush: &mut Option<Brush>,
    edits: &mut Vec<Edit>,
) {
    let size = Vec2::new(ui.available_width(), 120.0);
    let (resp, painter) = ui.allocate_painter(size, Sense::click_and_drag());
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Canvas, true, format!("Histogram plot {}", p.id))
    });
    let r = resp.rect.shrink2(Vec2::new(4.0, 6.0));
    let scale = |c: u32| {
        if p.log {
            (f64::from(c) + 1.0).ln()
        } else {
            f64::from(c)
        }
    };
    let top = h.counts.iter().map(|&c| scale(c)).fold(1e-9, f64::max);
    let bw = r.width() / h.counts.len() as f32;
    for (k, (&c, &s)) in h.counts.iter().zip(&h.highlighted).enumerate() {
        let x0 = r.left() + k as f32 * bw;
        let bar = |v: u32| r.bottom() - (scale(v) / top) as f32 * r.height();
        if c > 0 {
            painter.rect_filled(
                Rect::from_min_max(Pos2::new(x0, bar(c)), Pos2::new(x0 + bw - 1.0, r.bottom())),
                0.0,
                tokens::TEXT_WEAK.gamma_multiply(0.7),
            );
        }
        if s > 0 {
            painter.rect_filled(
                Rect::from_min_max(Pos2::new(x0, bar(s)), Pos2::new(x0 + bw - 1.0, r.bottom())),
                0.0,
                SELECTED.gamma_multiply(0.9),
            );
        }
    }
    painter.line_segment(
        [r.left_bottom(), r.right_bottom()],
        Stroke::new(1.0, tokens::BORDER),
    );
    let to_val = |x: f32| h.min + f64::from((x - r.left()) / r.width()) * (h.max - h.min);
    // Brush: drag across a range of values.
    if resp.drag_started()
        && let Some(pos) = resp.interact_pointer_pos()
    {
        *brush = Some(Brush {
            plot: p.id,
            points: vec![pos],
        });
    }
    if let Some(b) = brush.as_mut().filter(|b| b.plot == p.id) {
        if let Some(pos) = resp.interact_pointer_pos() {
            if b.points.len() < 2 {
                b.points.push(pos);
            } else {
                b.points[1] = pos;
            }
        }
        if b.points.len() == 2 {
            let (a, c) = (
                b.points[0].x.min(b.points[1].x),
                b.points[0].x.max(b.points[1].x),
            );
            painter.rect_filled(
                Rect::from_min_max(Pos2::new(a, r.top()), Pos2::new(c, r.bottom())),
                0.0,
                crate::theme::accent().gamma_multiply(0.25),
            );
        }
        if resp.drag_stopped() {
            if b.points.len() == 2 {
                let (a, c) = (
                    b.points[0].x.min(b.points[1].x),
                    b.points[0].x.max(b.points[1].x),
                );
                let op = op_for(ui.input(|i| i.modifiers));
                edits.push((
                    "selection.set",
                    json!({"column": h.column, "min": to_val(a), "max": to_val(c), "op": op}),
                ));
            }
            *brush = None;
        }
    }
    if let Some(pos) = resp.hover_pos() {
        let v = to_val(pos.x);
        let k = (((pos.x - r.left()) / bw).floor() as usize).min(h.counts.len() - 1);
        resp.on_hover_text_at_pointer(format!(
            "{}: {}\n{} cells, {} selected",
            shown_name(&h.column),
            fmt_num(v),
            h.counts[k],
            h.highlighted[k]
        ));
    }
    ui.horizontal(|ui| {
        ui.weak(fmt_num(h.min));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.weak(fmt_num(h.max));
        });
    });
}

#[allow(clippy::too_many_arguments)]
fn scatter_plot(
    ui: &mut egui::Ui,
    p: &PlotSpec,
    s: &Scatter,
    d: &Detections,
    classes: &[PathClass],
    brush: &mut Option<Brush>,
    edits: &mut Vec<Edit>,
) {
    let w = ui.available_width();
    let size = Vec2::new(w, (w * 0.75).clamp(160.0, 320.0));
    let (resp, painter) = ui.allocate_painter(size, Sense::click_and_drag());
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Canvas, true, format!("Scatter plot {}", p.id))
    });
    let r = resp.rect.shrink(4.0);
    painter.rect_stroke(
        r,
        0.0,
        Stroke::new(1.0, tokens::BORDER),
        egui::StrokeKind::Inside,
    );
    let (xr, yr) = (s.xr, s.yr);
    let to_screen = |x: f32, y: f32| {
        Pos2::new(
            r.left() + ((f64::from(x) - xr.0) / (xr.1 - xr.0)) as f32 * r.width(),
            r.bottom() - ((f64::from(y) - yr.0) / (yr.1 - yr.0)) as f32 * r.height(),
        )
    };
    let to_data = |q: Pos2| {
        [
            xr.0 + f64::from((q.x - r.left()) / r.width()) * (xr.1 - xr.0),
            yr.0 + f64::from((r.bottom() - q.y) / r.height()) * (yr.1 - yr.0),
        ]
    };
    let sel = d.cell_selection();
    let painter = painter.with_clip_rect(r);
    if let Some(pts) = &s.points {
        // Every cell in its class colour, the selection on top in yellow.
        let any = !sel.is_empty();
        let mut mesh = egui::Mesh::default();
        let mut top = egui::Mesh::default();
        let dot = |m: &mut egui::Mesh, c: Pos2, rad: f32, col: Color32| {
            m.add_colored_rect(Rect::from_center_size(c, Vec2::splat(rad)), col);
        };
        let palette = crate::analysis::ClassColors::of(d, classes);
        for &(x, y, i) in pts {
            let c = to_screen(x, y);
            if sel.contains(i as usize) {
                dot(&mut top, c, 3.0, SELECTED);
            } else {
                let k = palette.color(d.items()[i as usize].class.as_deref());
                let a = if any { 70 } else { 170 };
                dot(
                    &mut mesh,
                    c,
                    2.2,
                    Color32::from_rgba_unmultiplied(k[0], k[1], k[2], a),
                );
            }
        }
        painter.add(mesh);
        painter.add(top);
    } else if let Some((bw, bh, all, hl)) = &s.bins {
        let (cw, ch) = (r.width() / *bw as f32, r.height() / *bh as f32);
        let max = all.iter().copied().max().unwrap_or(1).max(1);
        let lmax = f64::from(max).ln_1p();
        let mut mesh = egui::Mesh::default();
        for by in 0..*bh {
            for bx in 0..*bw {
                let k = by * bw + bx;
                let (a, h) = (all[k], hl[k]);
                if a == 0 {
                    continue;
                }
                let rect = Rect::from_min_size(
                    Pos2::new(r.left() + bx as f32 * cw, r.top() + by as f32 * ch),
                    Vec2::new(cw + 0.5, ch + 0.5),
                );
                let t = if p.log {
                    f64::from(a).ln_1p() / lmax
                } else {
                    (f64::from(a) / f64::from(max)).sqrt()
                };
                let col = if h > 0 {
                    SELECTED.gamma_multiply((0.35 + 0.65 * (f64::from(h) / f64::from(a))) as f32)
                } else {
                    tokens::TEXT.gamma_multiply((0.12 + 0.88 * t) as f32)
                };
                mesh.add_colored_rect(rect, col);
            }
        }
        painter.add(mesh);
    }
    // Lasso.
    if resp.drag_started()
        && let Some(pos) = resp.interact_pointer_pos()
    {
        *brush = Some(Brush {
            plot: p.id,
            points: vec![pos],
        });
    }
    if let Some(b) = brush.as_mut().filter(|b| b.plot == p.id) {
        if let Some(pos) = resp.interact_pointer_pos()
            && b.points.last().is_none_or(|l| l.distance(pos) > 2.0)
        {
            b.points.push(pos);
        }
        if b.points.len() > 1 {
            let mut pts = b.points.clone();
            pts.push(b.points[0]);
            painter.add(egui::Shape::line(
                pts,
                Stroke::new(1.5, crate::theme::accent()),
            ));
        }
        if resp.drag_stopped() {
            if b.points.len() >= 3 {
                let poly: Vec<[f64; 2]> = b.points.iter().map(|q| to_data(*q)).collect();
                let op = op_for(ui.input(|i| i.modifiers));
                edits.push((
                    "selection.set",
                    json!({"lasso": {"x": p.x, "y": p.y, "points": poly}, "op": op}),
                ));
            }
            *brush = None;
        }
    }
    // Click: the nearest cell within a few points.
    if resp.clicked()
        && let (Some(pos), Some(pts)) = (resp.interact_pointer_pos(), &s.points)
    {
        let best = pts
            .iter()
            .map(|&(x, y, i)| (to_screen(x, y).distance(pos), i))
            .filter(|(dist, _)| *dist < 6.0)
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let op = op_for(ui.input(|i| i.modifiers));
        match best {
            Some((_, i)) => edits.push(("selection.set", json!({"indices": [i], "op": op}))),
            None if op == "set" => edits.push(("selection.clear", json!({}))),
            None => {}
        }
    }
    if let Some(pos) = resp.hover_pos() {
        let v = to_data(pos);
        resp.on_hover_text_at_pointer(format!(
            "{}: {}\n{}: {}\nDrag to lasso cells ({} plotted)",
            p.x.as_deref().unwrap_or(""),
            fmt_num(v[0]),
            p.y.as_deref().unwrap_or(""),
            fmt_num(v[1]),
            s.n
        ));
    }
    ui.horizontal(|ui| {
        ui.weak(format!("x {} – {}", fmt_num(xr.0), fmt_num(xr.1)));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.weak(format!("y {} – {}", fmt_num(yr.0), fmt_num(yr.1)));
        });
    });
}

/// Blue to dark to red for z-scores from -2 to 2.
fn diverging(z: f64) -> Color32 {
    let t = (z / 2.0).clamp(-1.0, 1.0) as f32;
    let base = tokens::BG_RAISED;
    let (blue, red) = (
        Color32::from_rgb(70, 140, 255),
        Color32::from_rgb(240, 80, 70),
    );
    let mix = |a: Color32, b: Color32, t: f32| {
        Color32::from_rgb(
            (f32::from(a.r()) + (f32::from(b.r()) - f32::from(a.r())) * t) as u8,
            (f32::from(a.g()) + (f32::from(b.g()) - f32::from(a.g())) * t) as u8,
            (f32::from(a.b()) + (f32::from(b.b()) - f32::from(a.b())) * t) as u8,
        )
    };
    if t < 0.0 {
        mix(base, blue, -t)
    } else {
        mix(base, red, t)
    }
}

fn heatmap(ui: &mut egui::Ui, v: &Value, edits: &mut Vec<Edit>) {
    let classes: Vec<&str> = v["classes"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let cols: Vec<&str> = v["columns"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if classes.is_empty() || cols.is_empty() {
        ui.weak("Classify the cells (gating or populations) to compare classes.");
        return;
    }
    let label_w = 96.0;
    let cw = ((ui.available_width() - label_w) / cols.len() as f32).max(4.0);
    let ch = 16.0;
    let size = Vec2::new(label_w + cw * cols.len() as f32, ch * classes.len() as f32);
    let (resp, painter) = ui.allocate_painter(size, Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Canvas, true, "Heatmap plot"));
    let o = resp.rect.min;
    let font = egui::FontId::proportional(11.0);
    for (ri, c) in classes.iter().enumerate() {
        let y = o.y + ri as f32 * ch;
        let name = if c.is_empty() { "Unclassified" } else { c };
        painter.text(
            Pos2::new(o.x + 2.0, y + ch / 2.0),
            egui::Align2::LEFT_CENTER,
            name,
            font.clone(),
            tokens::TEXT_SECONDARY,
        );
        for ci in 0..cols.len() {
            let z = v["z"][ri][ci].as_f64().unwrap_or(0.0);
            painter.rect_filled(
                Rect::from_min_size(
                    Pos2::new(o.x + label_w + ci as f32 * cw, y),
                    Vec2::new(cw - 1.0, ch - 1.0),
                ),
                0.0,
                diverging(z),
            );
        }
    }
    if let Some(pos) = resp.hover_pos() {
        let ri = ((pos.y - o.y) / ch).floor() as usize;
        let ci = ((pos.x - o.x - label_w) / cw).floor();
        if ri < classes.len() && ci >= 0.0 && (ci as usize) < cols.len() {
            let ci = ci as usize;
            let mean = v["means"][ri][ci].as_f64().unwrap_or(f64::NAN);
            resp.clone().on_hover_text_at_pointer(format!(
                "{} · {}\nmean {} (z {:.2})\nClick to select the class",
                if classes[ri].is_empty() {
                    "Unclassified"
                } else {
                    classes[ri]
                },
                shown_name(cols[ci]),
                fmt_num(mean),
                v["z"][ri][ci].as_f64().unwrap_or(0.0)
            ));
        }
    }
    if resp.clicked()
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let ri = ((pos.y - o.y) / ch).floor() as usize;
        if ri < classes.len() {
            let op = op_for(ui.input(|i| i.modifiers));
            edits.push(("selection.set", json!({"class": classes[ri], "op": op})));
        }
    }
}

fn density_controls(
    ui: &mut egui::Ui,
    d: &Detections,
    ex: &ExploreState,
    st: &mut ExploreUi,
    edits: &mut Vec<Edit>,
) {
    let mut options: Vec<(String, String)> = vec![(String::new(), "All cells".into())];
    for c in patina_core::explore::class_counts(d, &CellSet::full(d.len())).keys() {
        if !c.is_empty() {
            options.push((format!("class:{c}"), format!("Class {c}")));
        }
    }
    for p in &d.explore.populations {
        options.push((format!("pop:{}", p.name), format!("Population {}", p.name)));
    }
    let label = |k: &str| {
        options
            .iter()
            .find(|(o, _)| o == k)
            .map_or("All cells".to_owned(), |(_, l)| l.clone())
    };
    let combo = |ui: &mut egui::Ui, salt: &str, val: &mut String| {
        egui::ComboBox::from_id_salt(salt)
            .width(160.0)
            .selected_text(label(val))
            .show_ui(ui, |ui| {
                for (k, l) in &options {
                    ui.selectable_value(val, k.clone(), l);
                }
            })
            .response
            .accessible_name(if salt == "density-cells" {
                "Cells"
            } else {
                "Positive"
            });
    };
    egui::Grid::new("density-form")
        .num_columns(2)
        .show(ui, |ui| {
            ui.label("Cells");
            combo(ui, "density-cells", &mut st.density_cells);
            ui.end_row();
            ui.label("Show");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut st.density_percent, false, "Density");
                ui.selectable_value(&mut st.density_percent, true, "% positive");
            });
            ui.end_row();
            if st.density_percent {
                ui.label("Positive");
                combo(ui, "density-positive", &mut st.density_positive);
                ui.end_row();
            }
            ui.label("Radius");
            ui.add(
                egui::DragValue::new(&mut st.density_radius)
                    .range(5.0..=2000.0)
                    .suffix(" µm"),
            )
            .accessible_name("Radius");
            ui.end_row();
        });
    let query_of = |k: &str| -> Value {
        if let Some(c) = k.strip_prefix("class:") {
            json!({"kind": "class", "class": c})
        } else if let Some(p) = k.strip_prefix("pop:") {
            json!({"kind": "population", "name": p})
        } else {
            json!({"kind": "all"})
        }
    };
    let ready = !st.density_percent || !st.density_positive.is_empty();
    if ui
        .add_enabled(ready, egui::Button::new("Create density map"))
        .clicked()
    {
        let mut args = json!({
            "query": query_of(&st.density_cells),
            "radius_um": st.density_radius,
            "measure": if st.density_percent { "percent_positive" } else { "count" },
        });
        if st.density_percent {
            args["positive"] = query_of(&st.density_positive);
        }
        edits.push(("density.create", args));
    }
    for l in &ex.densities {
        ui.horizontal(|ui| {
            let mut vis = l.visible;
            if ui
                .checkbox(&mut vis, "")
                .accessible_name(format!("Show {}", l.name))
                .changed()
            {
                edits.push(("density.set", json!({"id": l.id, "visible": vis})));
            }
            ui.label(&l.name).on_hover_text(format!(
                "max {} {}, radius {} µm",
                fmt_num(f64::from(l.map.max)),
                l.map.units,
                l.radius_um
            ));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .small_button("×")
                    .accessible_name(format!("Remove {}", l.name))
                    .clicked()
                {
                    edits.push(("density.remove", json!({"id": l.id})));
                }
                if ui
                    .small_button("Peak")
                    .on_hover_text("Centre the view on the hotspot")
                    .clicked()
                    && let Some(pk) = l.map.peak()
                {
                    edits.push(("view.set", json!({"center": pk})));
                }
            });
        });
    }
}

// ---- slide overlays ----

/// Viridis, sampled at 9 stops.
const VIRIDIS: [[u8; 3]; 9] = [
    [68, 1, 84],
    [71, 44, 122],
    [59, 81, 139],
    [44, 113, 142],
    [33, 144, 141],
    [39, 173, 129],
    [92, 200, 99],
    [170, 220, 50],
    [253, 231, 37],
];

pub fn viridis(t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0) * 8.0;
    let k = (t.floor() as usize).min(7);
    let f = t - k as f32;
    let (a, b) = (VIRIDIS[k], VIRIDIS[k + 1]);
    [0, 1, 2].map(|i| (f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * f) as u8)
}

fn density_image(l: &DensityLayer) -> egui::ColorImage {
    let m = &l.map;
    let top = if l.measure == DensityMeasure::PercentPositive {
        100.0
    } else {
        m.max.max(1e-9)
    };
    let mut rgba = Vec::with_capacity(m.width * m.height * 4);
    for &v in &m.values {
        if !v.is_finite() || (l.measure == DensityMeasure::Count && v <= top * 0.02) {
            rgba.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            let c = viridis(v / top);
            rgba.extend_from_slice(&[c[0], c[1], c[2], 255]);
        }
    }
    egui::ColorImage::from_rgba_unmultiplied([m.width, m.height], &rgba)
}

/// Draw the visible density maps over the slide, with a colour bar for the
/// top one.
pub fn paint_densities(
    painter: &egui::Painter,
    ctx: &egui::Context,
    ex: &ExploreState,
    st: &mut ExploreUi,
    vp: &patina_core::Viewport,
    screen: patina_core::Rect,
    canvas: Rect,
) {
    st.textures
        .retain(|id, _| ex.densities.iter().any(|l| l.id == *id));
    let mut legend = None;
    for l in ex.densities.iter().filter(|l| l.visible && l.map.width > 0) {
        let entry = st.textures.get(&l.id);
        let stale = entry.is_none_or(|(g, _)| *g != ex.generation);
        if stale {
            let tex = ctx.load_texture(
                format!("density-{}", l.id),
                density_image(l),
                egui::TextureOptions::LINEAR,
            );
            st.textures.insert(l.id, (ex.generation, tex));
        }
        let tex = &st.textures[&l.id].1;
        let m = &l.map;
        let a = vp.slide_to_screen(patina_core::Vec2::new(m.origin[0], m.origin[1]), screen);
        let b = vp.slide_to_screen(
            patina_core::Vec2::new(
                m.origin[0] + m.width as f64 * m.pixel,
                m.origin[1] + m.height as f64 * m.pixel,
            ),
            screen,
        );
        let rect = Rect::from_min_max(
            Pos2::new(a.x as f32, a.y as f32),
            Pos2::new(b.x as f32, b.y as f32),
        );
        painter.image(
            tex.id(),
            rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE.gamma_multiply(l.opacity),
        );
        legend = Some(l);
    }
    if let Some(l) = legend {
        let top = if l.measure == DensityMeasure::PercentPositive {
            100.0
        } else {
            f64::from(l.map.max)
        };
        // Bottom left, above the scale bar; the overview is in a top corner.
        let o = canvas.left_bottom() + Vec2::new(12.0, -46.0 - 56.0);
        let top = format!("{} {}", fmt_num(top), l.map.units);
        color_bar(painter, o, &l.name, ["0", &top]);
    }
}

/// A box with a title and the colours from the least to the most, its top
/// left corner at `o`.
pub fn color_bar(painter: &egui::Painter, o: Pos2, title: &str, ends: [&str; 2]) {
    let w: f32 = 140.0;
    let font = egui::FontId::proportional(11.0);
    let title = painter.layout_no_wrap(title.to_owned(), font.clone(), tokens::TEXT);
    let width = w.max(title.size().x) + 16.0;
    let bg = Rect::from_min_size(o, Vec2::new(width, 46.0));
    painter.rect_filled(bg, 4.0, tokens::BG_RAISED.gamma_multiply(0.9));
    painter.galley(o + Vec2::new(8.0, 6.0), title, tokens::TEXT);
    let bar = Rect::from_min_size(o + Vec2::new(8.0, 22.0), Vec2::new(w, 8.0));
    painter.add(ramp(bar));
    for (at, align, text) in [
        (bar.left_bottom(), egui::Align2::LEFT_TOP, ends[0]),
        (bar.right_bottom(), egui::Align2::RIGHT_TOP, ends[1]),
    ] {
        let at = at + Vec2::new(0.0, 2.0);
        painter.text(at, align, text, font.clone(), tokens::TEXT_SECONDARY);
    }
}

/// The colours from the least to the most, over `bar`.
pub fn ramp(bar: Rect) -> egui::Mesh {
    let mut mesh = egui::Mesh::default();
    let steps = 32;
    for k in 0..steps {
        let c = viridis(k as f32 / (steps - 1) as f32);
        let x0 = bar.left() + bar.width() * k as f32 / steps as f32;
        mesh.add_colored_rect(
            Rect::from_min_max(
                Pos2::new(x0, bar.top()),
                Pos2::new(x0 + bar.width() / steps as f32 + 0.5, bar.bottom()),
            ),
            Color32::from_rgb(c[0], c[1], c[2]),
        );
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viridis_runs_dark_to_yellow() {
        assert_eq!(viridis(0.0), [68, 1, 84]);
        assert_eq!(viridis(1.0), [253, 231, 37]);
        assert_eq!(viridis(2.0), [253, 231, 37]);
    }

    #[test]
    fn modifiers_pick_the_set_operation() {
        let m = |shift, alt| egui::Modifiers {
            shift,
            alt,
            ..Default::default()
        };
        assert_eq!(op_for(m(false, false)), "set");
        assert_eq!(op_for(m(true, false)), "add");
        assert_eq!(op_for(m(false, true)), "remove");
    }
}
