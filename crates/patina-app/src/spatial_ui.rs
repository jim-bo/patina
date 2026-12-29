//! Distances between cells, in the Cells card: what to measure, and the
//! result kept with the slide's cells. Every button is a `spatial.*`
//! command, as an agent would send it.

use std::collections::BTreeSet;

use egui::{Color32, RichText};
use patina_api::json;
use patina_core::Detections;
use patina_core::annotation::Annotations;
use patina_core::slide_cells::What;
use patina_core::spatial::{Spatial, UNCLASSIFIED, View};

use crate::annotate::Edit;
use crate::spatial::{MEASURE, REMOVE};
use crate::theme::tokens;

/// Classes shown in the table of neighbours; the file has them all.
const MOST: usize = 8;

/// What the section remembers between frames.
#[derive(Default)]
pub struct SpatialUi {
    from: String,
    to: String,
    radius: f64,
    within: String,
    border: String,
    band: f64,
    curve: f64,
    /// The plot of a curve that is shown.
    plot: usize,
    /// What was last seen of the cells and outlines, the classes there are,
    /// and whether the result is still about them.
    seen: Option<((u64, u64), Seen)>,
}

#[derive(Clone, Default)]
struct Seen {
    classes: Vec<String>,
    outlined: Vec<String>,
    current: bool,
}

fn look(d: &Detections, anns: &Annotations) -> Seen {
    let all = patina_core::explore::CellSet::full(d.len());
    let mut classes: Vec<(String, usize)> = patina_core::explore::class_counts(d, &all)
        .into_iter()
        .map(|(c, n)| (if c.is_empty() { UNCLASSIFIED.into() } else { c }, n))
        .collect();
    classes.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    let areas = anns.all().iter().filter(|a| a.shape.is_area());
    let outlined: BTreeSet<String> = areas.filter_map(|a| a.class.clone()).collect();
    let current = d.explore.spatial.as_ref();
    Seen {
        classes: classes.into_iter().map(|c| c.0).collect(),
        outlined: outlined.into_iter().collect(),
        current: current.is_none_or(|r| r.is_current(d, anns.all())),
    }
}

pub(crate) fn choose(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut String,
    options: &[String],
    none: Option<&str>,
    say: impl Fn(&str) -> String,
) {
    let l = ui.label(label);
    let now = match (value.is_empty(), none) {
        (true, Some(none)) => none.to_owned(),
        (true, None) => "Choose…".to_owned(),
        _ => say(value),
    };
    egui::ComboBox::from_id_salt(("spatial", label))
        .width(170.0)
        .selected_text(now)
        .show_ui(ui, |ui| {
            if let Some(none) = none {
                ui.selectable_value(value, String::new(), none);
            }
            for o in options {
                ui.selectable_value(value, o.clone(), say(o));
            }
        })
        .response
        .labelled_by(l.id);
    ui.end_row();
}

pub fn section(
    ui: &mut egui::Ui,
    d: &Detections,
    anns: &Annotations,
    may: bool,
    every: &mut Option<Option<What>>,
    st: &mut SpatialUi,
) -> Vec<Edit> {
    let mut edits = Vec::new();
    if d.is_empty() {
        return edits;
    }
    egui::CollapsingHeader::new("Distances between cells")
        .id_salt("explore-spatial")
        .default_open(d.explore.spatial.is_some())
        .show(ui, |ui| {
            let now = (d.generation(), anns.generation());
            if st.seen.as_ref().map(|s| s.0) != Some(now) {
                st.seen = Some((now, look(d, anns)));
                // What was measured last, to change one thing about it.
                if let Some(r) = &d.explore.spatial
                    && st.from.is_empty()
                    && st.to.is_empty()
                {
                    let s = r.settings.clone();
                    (st.from, st.to, st.within, st.border) = (s.from, s.to, s.within, s.border);
                    (st.radius, st.band, st.curve) = (s.radius_um, s.band_um, s.curve_um);
                }
            }
            let seen = st.seen.as_ref().map(|s| s.1.clone()).unwrap_or_default();
            if may {
                form(ui, &seen, st, &mut edits);
            }
            match &d.explore.spatial {
                Some(r) => {
                    let colored = d.colored_by().map(|b| b.0.column.as_str())
                        == r.columns.first().map(String::as_str);
                    result(ui, r, colored, seen.current, may, &mut st.plot, &mut edits);
                    // Offered by the caller, where there are other slides.
                    if every.is_some() {
                        let b = ui.button("Measure every slide like this…");
                        let b = b.on_hover_text(
                            "The other slides of the project, with the same settings, into the \
                             patient data",
                        );
                        if b.clicked() {
                            *every = Some(Some(What::Distances(r.settings.clone())));
                        }
                    }
                }
                None if !may => _ = ui.weak("Nothing has been measured on this slide."),
                None => {}
            }
        });
    edits
}

fn form(ui: &mut egui::Ui, seen: &Seen, st: &mut SpatialUi, edits: &mut Vec<Edit>) {
    if st.radius <= 0.0 {
        (st.radius, st.band, st.curve) = (30.0, 50.0, 100.0);
    }
    if seen.classes.len() < 2 {
        ui.weak(
            "The cells need classes first: use a detector that names them, or set gates and \
             phenotypes on a multiplex slide.",
        );
    }
    for (v, all) in [
        (&mut st.from, &seen.classes),
        (&mut st.to, &seen.classes),
        (&mut st.within, &seen.outlined),
        (&mut st.border, &seen.outlined),
    ] {
        if !all.contains(v) {
            v.clear();
        }
    }
    let same = |c: &str| c.to_owned();
    egui::Grid::new("spatial-form")
        .num_columns(2)
        .show(ui, |ui| {
            choose(ui, "From each", &mut st.from, &seen.classes, None, same);
            choose(ui, "To the nearest", &mut st.to, &seen.classes, None, same);
            let l = ui.label("Neighbours are within");
            ui.add(
                egui::DragValue::new(&mut st.radius)
                    .range(1.0..=500.0)
                    .suffix(" µm"),
            )
            .labelled_by(l.id)
            .on_hover_text("Between the centres of two cells");
            ui.end_row();
            let l = ui.label("Curves up to");
            ui.add(
                egui::DragValue::new(&mut st.curve)
                    .range(0.0..=500.0)
                    .suffix(" µm"),
            )
            .labelled_by(l.id)
            .on_hover_text("G-cross, Ripley's K and co-occurrence. 0 for none, else 10 or more");
            ui.end_row();
            let of = |c: &str| format!("In outlines of {c}");
            choose(
                ui,
                "Which cells",
                &mut st.within,
                &seen.outlined,
                Some("All cells"),
                of,
            );
            let none = "No bands";
            choose(
                ui,
                "Bands along the border of",
                &mut st.border,
                &seen.outlined,
                Some(none),
                same,
            );
            if !st.border.is_empty() {
                let l = ui.label("Each band is");
                ui.add(
                    egui::DragValue::new(&mut st.band)
                        .range(1.0..=2000.0)
                        .suffix(" µm wide"),
                )
                .labelled_by(l.id);
                ui.end_row();
            }
        });
    let ready = !st.from.is_empty() && !st.to.is_empty();
    if ui
        .add_enabled(ready, egui::Button::new("Measure distances"))
        .on_disabled_hover_text("Choose two classes of cells first. They may be the same.")
        .clicked()
    {
        if st.curve > 0.0 {
            st.curve = st.curve.max(10.0);
        }
        edits.push((
            MEASURE,
            json!({
                "from": st.from, "to": st.to, "radius_um": st.radius,
                "within": st.within, "border": st.border, "band_um": st.band,
                "curve_um": st.curve,
            }),
        ));
    }
}

/// Blue where a pair is rarer than chance, red where it is more common.
fn tint(ratio: f64) -> Color32 {
    let far = (ratio.max(1e-3).log2() / 3.0).clamp(-1.0, 1.0) as f32;
    let to = if far < 0.0 {
        Color32::from_rgb(60, 120, 220)
    } else {
        Color32::from_rgb(210, 80, 60)
    };
    to.gamma_multiply(far.abs() * 0.7)
}

/// How many times chance, in as many digits as mean something.
pub fn times(ratio: Option<f64>) -> String {
    match ratio {
        None => "–".into(),
        Some(r) if r >= 10.0 => format!("{r:.0}×"),
        Some(r) => format!("{r:.1}×").replace("0.0×", "<0.1×"),
    }
}

fn result(
    ui: &mut egui::Ui,
    r: &Spatial,
    colored: bool,
    current: bool,
    may: bool,
    plot: &mut usize,
    edits: &mut Vec<Edit>,
) {
    let s = &r.settings;
    ui.add_space(6.0);
    if !current {
        ui.colored_label(
            tokens::WARNING,
            "The cells or outlines have changed since this was measured. Measure again.",
        );
    }
    if let Some(p) = &r.pair {
        ui.label(RichText::new(format!("{} to the nearest {}", s.from, s.to)).strong());
        let [a, b, c] = p.quartiles;
        ui.label(format!(
            "Median {b:.1} µm; half of them between {a:.1} and {c:.1} µm"
        ));
        ui.label(format!(
            "{:.0}% have one within {} µm; {:.1} each on average",
            p.percent_within, s.radius_um, p.mean_count
        ));
        ui.weak(format!(
            "Cells: {} {}, {} {}",
            p.from_cells, s.from, p.to_cells, s.to
        ));
        ui.add_space(6.0);
    }
    if let Some(c) = &r.curves {
        curves(ui, &c.at_um, &r.views(), plot);
        ui.add_space(6.0);
    }
    if r.classes.len() > 1 {
        neighbours(ui, r);
    }
    if !r.bands.is_empty() {
        ui.add_space(6.0);
        ui.label(RichText::new(format!("Along the border of {}", s.border)).strong());
        let shown = bands_of(r);
        egui::ScrollArea::horizontal()
            .id_salt("spatial-bands-scroll")
            .show(ui, |ui| {
                egui::Grid::new("spatial-bands")
                    .num_columns(2 + shown.len())
                    .striped(true)
                    .show(ui, |ui| {
                        ui.weak(match r.bands.iter().all(|b| b.area_mm2.is_some()) {
                            true => "Cells per mm²",
                            false => "Cells per mm², or a count",
                        });
                        for c in &shown {
                            ui.strong(c);
                        }
                        ui.weak("Area");
                        ui.end_row();
                        for b in &r.bands {
                            ui.label(b.name());
                            for c in &shown {
                                let n = b.count(c);
                                match b.density(c) {
                                    Some(v) => ui.label(format!("{v:.0}")),
                                    None => ui.weak(format!("{n} cells")),
                                }
                                .on_hover_text(match b.area_mm2 {
                                    Some(a) => format!("{n} cells in {a:.3} mm²"),
                                    None => format!("{n} cells; the area is not known"),
                                });
                            }
                            ui.weak(match b.area_mm2 {
                                Some(a) => format!("{a:.2} mm²"),
                                None => "not known".into(),
                            });
                            ui.end_row();
                        }
                    });
            });
        if let Some(text) = r.inside_text(&shown) {
            ui.label(text);
        }
    }
    for n in &r.notes {
        ui.weak(n);
    }
    ui.weak(match r.checked.as_str() {
        "no" => "No one has checked these cells or their classes.",
        _ => "Whether a person checked these cells and their classes is not stated.",
    });
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("Export…")
            .on_hover_text("The numbers and how they were measured, as CSV")
            .clicked()
        {
            edits.push(("spatial.export", json!({})));
        }
        if let Some(c) = r.columns.first()
            && ui
                .button(if colored {
                    "Colour cells by class"
                } else {
                    "Colour cells by distance"
                })
                .on_hover_text(c)
                .clicked()
        {
            let by = if colored { "class" } else { c };
            edits.push(("detections.color-by", json!({"by": by})));
        }
        if may
            && ui
                .button("Remove result")
                .on_hover_text("The cells stay")
                .clicked()
        {
            edits.push((REMOVE, json!({})));
        }
    });
}

/// Colours for the lines of a plot. Purple is an AI's, so it is not here.
const HUES: [Color32; 8] = [
    Color32::from_rgb(0x33, 0x8c, 0xed),
    Color32::from_rgb(0xe7, 0x66, 0x24),
    Color32::from_rgb(0x00, 0xa8, 0x88),
    Color32::from_rgb(0xd2, 0x8e, 0x05),
    Color32::from_rgb(0xd5, 0x51, 0x81),
    Color32::from_rgb(0x8f, 0xbf, 0x3f),
    Color32::from_rgb(0x4f, 0xc9, 0xd9),
    Color32::from_rgb(0xc8, 0xb2, 0x8a),
];

/// A number on a plot, in as many digits as mean something.
fn figure(v: Option<f64>, unit: &str) -> String {
    match (v, unit) {
        (None, _) => "–".into(),
        (Some(0.0), "×") => "0×".into(),
        (Some(v), "×") if v < 1.995 => format!("{v:.2}×"),
        (v, "×") => times(v),
        (Some(v), "%") => format!("{v:.0}%"),
        (Some(v), _) => format!("{v:.0} {unit}"),
    }
}

/// The curves over distance, one plot at a time.
fn curves(ui: &mut egui::Ui, at: &[f64], views: &[View], plot: &mut usize) {
    ui.label(RichText::new("Curves over distance").strong());
    ui.horizontal_wrapped(|ui| {
        for (i, v) in views.iter().enumerate() {
            ui.selectable_value(plot, i, v.name);
        }
    });
    let (Some(v), Some(last)) = (views.get(*plot).or(views.first()), at.last()) else {
        return;
    };
    let size = egui::vec2(ui.available_width().clamp(200.0, 520.0), 170.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
    let area = egui::Rect::from_min_max(
        rect.min + egui::vec2(44.0, 8.0),
        rect.max - egui::vec2(10.0, 20.0),
    );
    let known = || v.lines.iter().flat_map(|l| &l.values).flatten();
    let least = if v.unit == "%" { 10.0 } else { 1.0 };
    let top = known().fold(least, |a: f64, b| a.max(*b));
    let low = known().fold(0.0, |a: f64, b| a.min(*b));
    let tall = (top - low) * 1.08;
    let to = |x: f64, y: f64| {
        egui::pos2(
            area.left() + (x / last) as f32 * area.width(),
            area.bottom() - ((y - low) / tall).min(1.0) as f32 * area.height(),
        )
    };
    let p = ui.painter_at(rect);
    let font = egui::FontId::proportional(tokens::SMALL_SIZE);
    // Zero in the middle's place where the curves go below it.
    let middle = if low < 0.0 { 0.0 } else { top / 2.0 };
    for (y, share) in [(low, 0.0), (middle, 0.5), (top, 1.0)] {
        let x = last * share;
        p.hline(area.x_range(), to(0.0, y).y, (1.0, tokens::BORDER));
        let left = to(0.0, y) - egui::vec2(6.0, 0.0);
        let (side, below) = (egui::Align2::RIGHT_CENTER, egui::Align2::CENTER_TOP);
        p.text(
            left,
            side,
            figure(Some(y), v.unit),
            font.clone(),
            tokens::TEXT_WEAK,
        );
        let under = to(x, low) + egui::vec2(if share == 1.0 { -10.0 } else { 0.0 }, 5.0);
        p.text(
            under,
            below,
            format!("{x:.0} µm"),
            font.clone(),
            tokens::TEXT_WEAK,
        );
    }
    for (i, two) in v.range.windows(2).enumerate() {
        if let [[Some(a), Some(b)], [Some(c), Some(d)]] = two {
            let shape = vec![
                to(at[i], *a),
                to(at[i], *b),
                to(at[i + 1], *d),
                to(at[i + 1], *c),
            ];
            let grey = tokens::TEXT_WEAK.gamma_multiply(0.3);
            p.add(egui::Shape::convex_polygon(shape, grey, egui::Stroke::NONE));
        }
    }
    let colour = |i: usize| match v.lines[i].reference {
        true => tokens::TEXT_WEAK,
        false => HUES[v.lines[i].hue % HUES.len()],
    };
    for (i, l) in v.lines.iter().enumerate() {
        let known = at.iter().zip(&l.values);
        let points: Vec<egui::Pos2> = known.filter_map(|(x, y)| Some(to(*x, (*y)?))).collect();
        if l.reference {
            // Chance is dashed, and a second line to compare with is dotted.
            let chance = l.name.starts_with("Chance");
            let (dash, gap) = if chance { (5.0, 4.0) } else { (1.5, 4.0) };
            let line = (1.5, colour(i));
            p.extend(egui::Shape::dashed_line(&points, line, dash, gap));
        } else {
            p.add(egui::Shape::line(points, egui::Stroke::new(2.0, colour(i))));
        }
    }
    // The numbers at the pointer, or at the last distance.
    let over = response.hover_pos().map(|h| {
        let x = f64::from((h.x - area.left()) / area.width()) * at.len() as f64;
        (x.round() as usize).clamp(1, at.len()) - 1
    });
    if let Some(i) = over {
        p.vline(
            to(at[i], low).x,
            area.y_range(),
            (1.0, tokens::TEXT_SECONDARY),
        );
    }
    let i = over.unwrap_or(at.len() - 1);
    ui.weak(format!("At {} µm:", at[i]));
    for (k, l) in v.lines.iter().enumerate() {
        ui.horizontal(|ui| {
            let (dot, _) = ui.allocate_exact_size(egui::vec2(14.0, 3.0), egui::Sense::hover());
            ui.painter().rect_filled(dot, 1.0, colour(k));
            ui.label(format!("{}: {}", l.name, figure(l.values[i], v.unit)));
        });
    }
    ui.weak(&v.text);
}

/// The classes to show bands of: those measured, else the most common.
fn bands_of(r: &Spatial) -> Vec<String> {
    let s = &r.settings;
    let mut out: Vec<String> = vec![s.from.clone(), s.to.clone()];
    out.retain(|c| !c.is_empty());
    out.dedup();
    if out.is_empty() {
        out = common(r).into_iter().take(3).collect();
    }
    out
}

fn common(r: &Spatial) -> Vec<String> {
    let mut all: Vec<(&String, &usize)> = r.classes.iter().collect();
    all.sort_by_key(|(_, n)| std::cmp::Reverse(**n));
    all.into_iter().map(|c| c.0.clone()).collect()
}

fn neighbours(ui: &mut egui::Ui, r: &Spatial) {
    ui.label(RichText::new("Neighbours, against chance").strong())
        .on_hover_text(
            "How often two classes lie within the distance above of each other, compared with \
             the same cells having their classes dealt out at random. 1× is chance.",
        );
    let all = common(r);
    let shown = &all[..all.len().min(MOST)];
    egui::ScrollArea::horizontal()
        .id_salt("spatial-neighbours")
        .show(ui, |ui| {
            egui::Grid::new("spatial-neighbours").show(ui, |ui| {
                ui.label("");
                for c in shown {
                    ui.strong(c);
                }
                ui.end_row();
                for a in shown {
                    ui.strong(a);
                    for b in shown {
                        let c = r.contact(a, b);
                        let ratio = c.and_then(|c| c.ratio);
                        let fill = ratio.map_or(Color32::TRANSPARENT, tint);
                        egui::Frame::new()
                            .fill(fill)
                            .inner_margin(4)
                            .show(ui, |ui| ui.label(times(ratio)))
                            .response
                            .on_hover_text(c.map_or(String::new(), |c| {
                                format!(
                                    "{a} beside {b}: {} pairs, {:.0} by chance",
                                    c.pairs, c.expected
                                )
                            }));
                    }
                    ui.end_row();
                }
            });
        });
    ui.weak(format!(
        "Pairs within {} µm. 1× is chance: the same cells with their classes dealt out at random.",
        r.settings.radius_um
    ));
    if all.len() > MOST {
        ui.weak(format!(
            "The {MOST} most common classes. Export has them all."
        ));
    }
}
